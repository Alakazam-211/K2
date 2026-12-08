//! Unpair, block and unblock a paired server (0.47.2).
//!
//! Before 0.47.2 nothing but a hand edit of `federation-peers.json` could
//! take a paired server off this one. These are the three store changes;
//! the daemon's `federation_peer_revoke` wraps them in the owner/admin
//! routes, ends what is in flight with that server and writes the audit
//! line.
//!
//! - **Unpair** forgets the pairing: the peer's row (its pinned key, its
//!   permissions, its address) is removed. Its next request is an unknown
//!   peer's, and the two owners can pair again later. A blocked peer is
//!   never unpaired (that would lift the block): unblock it first.
//! - **Block** keeps the row and sets it [`PeerTrust::Blocked`], with who
//!   and when ([`PeerBlock`]). Every gate refuses a blocked peer (ingress,
//!   sends, address notices, compute and vault federation), and pairing
//!   refuses it too (`pairing::apply_pair_confirm`,
//!   `pairing_v2::pin_if_new` and `pairing_v2::confirm`), so a re-pair
//!   can't undo it. The epoch is bumped.
//! - **Unblock** gives back the trust the peer had before the block (a
//!   row that was set Blocked by hand comes back Pending: never Trusted
//!   without a pairing). The epoch is bumped again.
//!
//! Pure store changes: the caller runs them inside [`PeerStore::transact`].

use chrono::{DateTime, Utc};

use super::peers::{PeerBlock, PeerStore, PeerTrust};

/// Why a change was refused. Each one changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevokeError {
    /// No pinned peer has that fingerprint.
    UnknownPeer,
    /// Unpair asked for a blocked peer.
    Blocked,
    /// Unblock asked for a peer that is not blocked.
    NotBlocked,
}

impl RevokeError {
    /// The stable machine word.
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnknownPeer => "peer_not_found",
            Self::Blocked => "peer_blocked",
            Self::NotBlocked => "peer_not_blocked",
        }
    }
}

impl std::fmt::Display for RevokeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownPeer => write!(f, "no paired server has that fingerprint"),
            Self::Blocked => write!(
                f,
                "that server is blocked; unpairing it would lift the block. Unblock it first, or keep it blocked"
            ),
            Self::NotBlocked => write!(f, "that server is not blocked"),
        }
    }
}

impl std::error::Error for RevokeError {}

/// Block the peer `fp`: `Ok(true)` when it was blocked now, `Ok(false)`
/// when it was blocked already (nothing changes, the first block's who and
/// when stay).
pub fn block(store: &mut PeerStore, fp: &str, by: &str, now: DateTime<Utc>) -> Result<bool, RevokeError> {
    let peer = store.get_mut(fp).ok_or(RevokeError::UnknownPeer)?;
    if peer.trust == PeerTrust::Blocked {
        return Ok(false);
    }
    peer.block = Some(PeerBlock { at: now, by: by.to_string(), trust_before: peer.trust });
    peer.trust = PeerTrust::Blocked;
    peer.epoch = peer.epoch.saturating_add(1);
    Ok(true)
}

/// Lift the block on `fp`: the trust it had before (Pending when nothing
/// recorded one). Returns that trust.
pub fn unblock(store: &mut PeerStore, fp: &str) -> Result<PeerTrust, RevokeError> {
    let peer = store.get_mut(fp).ok_or(RevokeError::UnknownPeer)?;
    if peer.trust != PeerTrust::Blocked {
        return Err(RevokeError::NotBlocked);
    }
    let back = match peer.block.take() {
        Some(b) if b.trust_before != PeerTrust::Blocked => b.trust_before,
        _ => PeerTrust::Pending,
    };
    peer.trust = back;
    peer.epoch = peer.epoch.saturating_add(1);
    Ok(back)
}

/// Forget the pairing with `fp`: its row is removed. Refused for a
/// blocked peer.
pub fn unpair(store: &mut PeerStore, fp: &str) -> Result<super::FederationPeer, RevokeError> {
    let peer = store.get(fp).cloned().ok_or(RevokeError::UnknownPeer)?;
    if peer.trust == PeerTrust::Blocked {
        return Err(RevokeError::Blocked);
    }
    store.remove(fp);
    Ok(peer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::federation::{pairing_v2, FederationPeer};

    fn pem() -> String {
        rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key").public_key_pem()
    }

    fn trusted(store: &mut PeerStore) -> String {
        let fp = store.upsert(FederationPeer::pin("p", "p", pem()).expect("pin"));
        store.set_trust(&fp, PeerTrust::Trusted);
        store.grant(&fp, "inbound");
        fp
    }

    #[test]
    fn block_refuses_the_gate_and_records_who_and_when() {
        let mut store = PeerStore::default();
        let fp = trusted(&mut store);
        assert!(store.require_peer(&fp, "inbound").is_ok());
        let now = Utc::now();
        assert_eq!(block(&mut store, &fp, "user:ann", now), Ok(true));
        let p = store.get(&fp).expect("row kept");
        assert_eq!(p.trust, PeerTrust::Blocked);
        assert_eq!(p.epoch, 1);
        assert_eq!(p.block, Some(PeerBlock { at: now, by: "user:ann".into(), trust_before: PeerTrust::Trusted }));
        assert!(p.capabilities.contains("inbound"), "the permissions stay for an unblock");
        assert!(matches!(store.require_peer(&fp, "inbound"), Err(crate::federation::RequirePeerError::NotTrusted(PeerTrust::Blocked))));
        // Blocking again changes nothing (the first who and when stay).
        assert_eq!(block(&mut store, &fp, "owner-token", Utc::now()), Ok(false));
        assert_eq!(store.get(&fp).unwrap().block.as_ref().unwrap().by, "user:ann");
        assert_eq!(store.get(&fp).unwrap().epoch, 1);
    }

    #[test]
    fn unblock_gives_back_the_trust_before() {
        let mut store = PeerStore::default();
        let fp = trusted(&mut store);
        block(&mut store, &fp, "owner-token", Utc::now()).unwrap();
        assert_eq!(unblock(&mut store, &fp), Ok(PeerTrust::Trusted));
        let p = store.get(&fp).unwrap();
        assert_eq!((p.trust, p.block.clone(), p.epoch), (PeerTrust::Trusted, None, 2));
        assert!(store.require_peer(&fp, "inbound").is_ok(), "unblock restores");
        assert_eq!(unblock(&mut store, &fp), Err(RevokeError::NotBlocked));
    }

    #[test]
    fn a_hand_set_block_unblocks_to_pending_never_trusted() {
        let mut store = PeerStore::default();
        let fp = trusted(&mut store);
        store.set_trust(&fp, PeerTrust::Blocked);
        assert_eq!(unblock(&mut store, &fp), Ok(PeerTrust::Pending));
        assert!(store.require_peer(&fp, "inbound").is_err());
    }

    #[test]
    fn unpair_removes_the_row_and_refuses_a_blocked_peer() {
        let mut store = PeerStore::default();
        let fp = trusted(&mut store);
        let gone = unpair(&mut store, &fp).expect("unpair");
        assert_eq!(gone.fingerprint, fp);
        assert!(store.get(&fp).is_none());
        assert_eq!(store.require_peer(&fp, "inbound").map(|_| ()), Err(crate::federation::RequirePeerError::UnknownPeer));
        assert_eq!(unpair(&mut store, &fp).map(|_| ()), Err(RevokeError::UnknownPeer));

        let fp2 = trusted(&mut store);
        block(&mut store, &fp2, "owner-token", Utc::now()).unwrap();
        assert_eq!(unpair(&mut store, &fp2).map(|_| ()), Err(RevokeError::Blocked));
        assert_eq!(store.get(&fp2).unwrap().trust, PeerTrust::Blocked, "a refused unpair changes nothing");
    }

    #[test]
    fn unknown_peer_changes_nothing() {
        let mut store = PeerStore::default();
        assert_eq!(block(&mut store, "nope", "owner-token", Utc::now()), Err(RevokeError::UnknownPeer));
        assert_eq!(unblock(&mut store, "nope"), Err(RevokeError::UnknownPeer));
    }

    /// A blocked peer stays blocked through every pairing path: a v1
    /// request keeps the row, the v1 and v2 confirms refuse it.
    #[test]
    fn a_block_survives_a_re_pair_attempt() {
        let mut store = PeerStore::default();
        let key = pem();
        let fp = store.upsert(FederationPeer::pin("p", "p", key.clone()).expect("pin"));
        store.set_trust(&fp, PeerTrust::Trusted);
        block(&mut store, &fp, "owner-token", Utc::now()).unwrap();
        let local = "00".repeat(32);
        let req = crate::federation::PairRequest {
            label: "p".into(),
            subdomain: "p".into(),
            base_url: String::new(),
            public_key_pem: key,
        };
        let out = crate::federation::apply_pair_request(&mut store, &req, &local).expect("request");
        assert_eq!(out.trust, PeerTrust::Blocked, "a request never rewrites a blocked row");
        let sas = crate::federation::sas_code(&local, &fp);
        assert!(crate::federation::apply_pair_confirm(&mut store, &fp, &sas, &local, &[]).is_err());
        assert!(pairing_v2::confirm(&mut store, &local, &fp, &sas, &[], Utc::now()).is_err());
        assert_eq!(store.get(&fp).unwrap().trust, PeerTrust::Blocked);
    }

    #[test]
    fn a_store_with_a_block_round_trips() {
        crate::tunnel::test_support::with_temp_home(|| {
            let mut store = PeerStore::default();
            let fp = trusted(&mut store);
            let now = Utc::now();
            block(&mut store, &fp, "user:ann", now).unwrap();
            store.save().expect("save");
            let back = PeerStore::load().expect("load");
            assert_eq!(back.get(&fp).unwrap().block, Some(PeerBlock { at: now, by: "user:ann".into(), trust_before: PeerTrust::Trusted }));
        });
    }
}
