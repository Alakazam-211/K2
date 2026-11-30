//! A read-only look at a vault's header, for K2's last release's retire
//! mode (the switch to K5): it deletes K2's old box key only when the vault
//! there is the one K2's anchor guards, re-keyed since (a higher
//! generation), and none of K2's keys still passes its header check.

use std::path::Path;

use rusqlite::Connection;

use super::{load_header, vid_bytes};
use crate::crypto::{self, hkdf32, hmac_verify};
use crate::error::{Result, VaultError};

/// `<dir>/vault.db`'s header: its vault id, its generation, and whether any
/// of `keys` (raw 32-byte box keys) passes its header check. Opens the
/// database read-only and writes nothing.
pub fn probe_header(dir: &Path, keys: &[&[u8]]) -> Result<(String, u64, bool)> {
    let path = dir.join("vault.db");
    let conn = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let (h, mac) = load_header(&conn)?.ok_or_else(|| VaultError::new("vault_missing", 404, "the vault has no header"))?;
    let vid = vid_bytes(&h.vault_id)?;
    let input = h.mac_input();
    let opens = keys.iter().any(|k| k.len() == 32 && hmac_verify(&hkdf32(k, &vid, crypto::INFO_HEADER), &input, &mac));
    Ok((h.vault_id, h.gen, opens))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::confirm::KdfCost;
    use crate::fsutil::TestDir;
    use crate::keystore::fake::FakeKeyStore;
    use crate::{KeyStore, LocalVault, OpenOptions};

    #[test]
    fn the_probe_names_the_vault_and_only_its_key_opens_it() {
        let d = TestDir::new("probe");
        let ks: Arc<dyn KeyStore> = Arc::new(FakeKeyStore::new());
        let v = LocalVault::open(d.path().join("vault"), ks.clone(), OpenOptions { kdf: KdfCost::Floor }).expect("open");
        let id = v.vault_id().to_string();
        drop(v);
        let kek = ks.load().unwrap().expect("a key");
        let (vid, gen, opens) = probe_header(&d.path().join("vault"), &[&kek.as_bytes()[..]]).unwrap();
        assert_eq!(vid, id);
        let anchor = ks.anchor().unwrap().expect("an anchor");
        assert_eq!(Some(vid.as_str()), anchor.vault_id.as_deref());
        assert_eq!(gen, anchor.gen);
        assert!(opens, "the vault's own key opens it");
        let other = [7u8; 32];
        let (_, _, opens) = probe_header(&d.path().join("vault"), &[&other[..]]).unwrap();
        assert!(!opens, "another key doesn't");
        let (_, _, opens) = probe_header(&d.path().join("vault"), &[&other[..], &kek.as_bytes()[..]]).unwrap();
        assert!(opens, "any one of the keys");
        assert!(!probe_header(&d.path().join("vault"), &[]).unwrap().2);
        assert!(probe_header(&d.path().join("missing"), &[]).is_err());
    }
}
