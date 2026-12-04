//! The second-step factors' secrets in the vault: the daemon's
//! [`FactorSecrets`] (k2-core's factor logic talks only to that seam and
//! doesn't link the vault).
//!
//! Every entry is a `system` secret in scope `engine:auth-factors`, kind
//! `hmac_key`, delivery `none` (no route and no consumer can read one), the
//! same pattern as the chat-pass keyring (`crate::chat_pass::keyring`).
//! Entry names: `k2_core::auth_factors::secrets`.
//!
//! The vault comes from a source, by default [`crate::vault::get`]: when the
//! vault isn't open the source fails and every call answers
//! [`FactorError::VaultLocked`]. Nothing is cached in memory, so a check
//! never passes on a seed read before the vault closed.
//!
//! Dark: nothing builds one yet (M1/U1 do).

use std::sync::Arc;

use k2_core::auth_factors::secrets::{ENGINE, RECOVERY_KEY};
use k2_core::auth_factors::{FactorError, FactorSecrets};
use k2_vault::{
    Actor, Delivery, Kind, LocalVault, Namespace, PutMode, PutRequest, Requester, Scope, SecretBytes, SecretStatus,
    SecretStore, Selector, Use, VaultError,
};
use zeroize::Zeroizing;

/// Gives the open vault, or why there isn't one.
pub type VaultSource = Arc<dyn Fn() -> Result<Arc<LocalVault>, VaultError> + Send + Sync>;

/// [`FactorSecrets`] over the vault.
pub struct VaultFactorSecrets {
    source: VaultSource,
}

impl Default for VaultFactorSecrets {
    /// Over the daemon's vault ([`crate::vault::get`]).
    fn default() -> VaultFactorSecrets {
        VaultFactorSecrets::new(Arc::new(super::get))
    }
}

impl VaultFactorSecrets {
    pub fn new(source: VaultSource) -> VaultFactorSecrets {
        VaultFactorSecrets { source }
    }

    fn vault(&self) -> Result<Arc<LocalVault>, FactorError> {
        (self.source)().map_err(|_| FactorError::VaultLocked)
    }

    fn actor() -> Actor {
        Actor::System(ENGINE.to_string())
    }

    fn sel(name: &str) -> Selector {
        Selector::system(Scope::engine(ENGINE), name)
    }
}

fn store_err(what: &str, e: &VaultError) -> FactorError {
    FactorError::Store(format!("vault {what}: {}", e.code))
}

impl FactorSecrets for VaultFactorSecrets {
    fn put_new(&self, name: &str, value: &[u8]) -> Result<(), FactorError> {
        let v = self.vault()?;
        let mut r = PutRequest::new(Namespace::System, Scope::engine(ENGINE), name, Kind::HmacKey);
        r.default_delivery = Some(Delivery::None);
        r.delivery_ceiling = Some(Delivery::None);
        r.origin = format!("system:{ENGINE}");
        r.description = if name == RECOVERY_KEY {
            "Sign-in recovery code key".into()
        } else {
            "Sign-in authenticator seed".into()
        };
        r.mode = PutMode::Create;
        v.put(r, SecretBytes::from_slice(value), &Self::actor()).map(|_| ()).map_err(|e| store_err("write", &e))
    }

    fn get(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>, FactorError> {
        let v = self.vault()?;
        match v.meta(&Self::sel(name), &Self::actor()) {
            Ok(m) if m.status == SecretStatus::Active => {}
            Ok(_) => return Ok(None),
            Err(e) if e.status == 404 => return Ok(None),
            Err(e) => return Err(store_err("meta", &e)),
        }
        let r = v
            .resolve(&Self::sel(name), Use::System, &Requester::System(ENGINE.to_string()))
            .map_err(|e| store_err("read", &e))?;
        Ok(Some(Zeroizing::new(r.value.expose().to_vec())))
    }

    fn destroy(&self, name: &str) -> Result<(), FactorError> {
        let v = self.vault()?;
        match v.destroy(&Self::sel(name), &Self::actor()) {
            Ok(()) => Ok(()),
            Err(e) if e.status == 404 || e.code == "secret_destroyed" => Ok(()),
            Err(e) => Err(store_err("destroy", &e)),
        }
    }
}

#[cfg(test)]
#[path = "auth_factors_tests.rs"]
mod tests;
