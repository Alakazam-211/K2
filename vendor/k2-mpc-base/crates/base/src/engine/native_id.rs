//! Which native document a host is asked keys for (feature `native`): kept apart from the keys
//! themselves (`keys.rs`), since it is no secret.

/// Which native document a host is asked keys for ([`crate::session::NativeKeysFor::keys`]):
/// the store's salt (16 random bytes, minted once per store) and the doc's id in that store.
/// Both stay the same for the doc's life (a rename changes neither), and no two documents share
/// them, in one store or in two (two stores' ids may be alike; their salts aren't). A host
/// derives the doc's two keys from it and a secret of its own, for example HKDF-SHA256 of
/// [`NativeDocId::bytes`] under its master secret, with a distinct label for each key. Not
/// secret itself: the salt is in the kit's store, beside the ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NativeDocId {
    salt: [u8; 16],
    doc: u64,
}

impl NativeDocId {
    pub(crate) fn new(salt: [u8; 16], doc: u64) -> NativeDocId {
        NativeDocId { salt, doc }
    }

    /// The store's salt.
    pub fn store_salt(&self) -> [u8; 16] {
        self.salt
    }

    /// The doc's id in its store.
    pub fn doc(&self) -> u64 {
        self.doc
    }

    /// The salt, then the doc's id (8 bytes, big-endian): the 24 bytes a host's derivation takes.
    pub fn bytes(&self) -> [u8; 24] {
        let mut b = [0u8; 24];
        b[..16].copy_from_slice(&self.salt);
        b[16..].copy_from_slice(&self.doc.to_be_bytes());
        b
    }
}
