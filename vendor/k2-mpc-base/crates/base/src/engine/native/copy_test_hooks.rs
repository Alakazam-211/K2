//! Test builds only: the hooks of blame's copy of a native doc ([`super::NativeCopier::load`]):
//! the keys it loads under, for the rows that show a copy the engine refuses is reported, never
//! taken for a blame mismatch; and a count of the copies loaded.

use kessel_crdt::admit::{DigestKey, StoreSecret};
use kessel_crdt::api::Config;

/// Test builds only: which keys blame's copy loads under ([`NativeCopier::load`]), for the rows
/// that show a copy the engine refuses is reported, never taken for a blame mismatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CopyKeys {
    /// The doc's own (every build but these rows).
    Doc,
    /// Another store secret.
    WrongSecret,
    /// No store secret.
    NoSecret,
    /// Another digest key.
    WrongDigestKey,
}

thread_local! {
    /// Test builds only: the keys the next copies on this thread load under.
    pub(crate) static COPY_KEYS: std::cell::Cell<CopyKeys> = const { std::cell::Cell::new(CopyKeys::Doc) };
    /// Test builds only: copies loaded on this thread ([`NativeCopier::load`]).
    pub(crate) static COPY_LOADS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The keys the copy's `config` holds, as [`COPY_KEYS`] says on this thread.
pub(super) fn keys_for_copy(config: &mut Config) {
    match COPY_KEYS.with(std::cell::Cell::get) {
        CopyKeys::Doc => {}
        CopyKeys::WrongSecret => config.store_secret = Some(StoreSecret::from_bytes([0x5a; 32])),
        CopyKeys::NoSecret => config.store_secret = None,
        CopyKeys::WrongDigestKey => config.digest_key = DigestKey::from_bytes([0xa5; 32]),
    }
}
