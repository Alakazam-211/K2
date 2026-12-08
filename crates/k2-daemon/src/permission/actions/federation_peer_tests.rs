//! `federation.peer-unpair` / `federation.peer-block` (0.47.1): the
//! specs, the fingerprint pinned at the ask, the checks and the Allow.

use super::*;
use crate::test_support::with_temp_home;
use k2_core::federation::FederationPeer;

fn pin_trusted(sub: &str) -> (rcgen::KeyPair, String) {
    let k = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key");
    let fp = PeerStore::transact(|s| {
        let fp = s.upsert(FederationPeer::pin("peer", sub, k.public_key_pem())?);
        s.set_trust(&fp, PeerTrust::Trusted);
        Ok::<_, String>((fp, true))
    })
    .expect("io")
    .expect("pin");
    (k, fp)
}

fn ctx(action: &str, peer: &str) -> Ctx {
    let mut params = Map::new();
    params.insert("peer".into(), json!(peer));
    pin(action, &mut params);
    Ctx { workspace_id: "ws-1".into(), workspace_handle: "builder".into(), params }
}

#[test]
fn the_specs_pass_the_catalog_checks() {
    for spec in [&UNPAIR, &BLOCK] {
        k2_core::permission::catalog::validate(spec).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((spec.floor, spec.direction, spec.proof), (Floor::Admin, Direction::Tighten, Proof::Click), "{}", spec.id);
        assert!(!spec.words.what_changes.contains("K2"), "{}", spec.id);
    }
    assert_eq!(NOT_CARDABLE[0].id, "federation.peer-unblock");
}

#[test]
fn the_ask_pins_the_fingerprint_and_a_re_keyed_server_is_stale() {
    with_temp_home(|| {
        let (_, fp) = pin_trusted("peer");
        let c = ctx(BLOCK_ACTION, "peer");
        assert_eq!(c.params[PINNED_FP], json!(fp));
        assert_eq!(check_block(&c), Check::Needed);
        // The same name on another key now: the card no longer holds.
        PeerStore::transact(|s| Ok::<_, String>((s.remove(&fp), true))).unwrap().unwrap();
        pin_trusted("peer");
        assert!(matches!(check_block(&c), Check::Moved(_)), "{:?}", check_block(&c));
        // A name nothing matches pins nothing.
        let none = ctx(BLOCK_ACTION, "nowhere");
        assert!(none.params.get(PINNED_FP).is_none());
        assert!(matches!(check_unpair(&none), Check::Moved(_)));
    });
}

#[test]
fn allow_runs_the_change_as_the_person_and_records_who_asked() {
    with_temp_home(|| {
        let (_, fp) = pin_trusted("peer");
        let c = ctx(BLOCK_ACTION, "peer");
        match apply_block(&c, &Answerer::OwnerToken, None) {
            Applied::Done { message } => assert!(message.starts_with("Blocked peer"), "{message}"),
            other => panic!("{other:?}"),
        }
        let p = PeerStore::load().unwrap().get(&fp).cloned().unwrap();
        assert_eq!(p.trust, PeerTrust::Blocked);
        assert_eq!(p.block.unwrap().by, "owner-token (asked by agent:builder)");
        let lines: Vec<Value> =
            k2_core::auth_audit::read_all().unwrap().into_iter().filter(|e| e["event"] == "federation-peer-block").collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0]["outcome"].as_str().unwrap().ends_with("askedBy=agent:builder via=permission-card"), "{lines:?}");
        // Asked again: already done.
        assert_eq!(check_block(&ctx(BLOCK_ACTION, "peer")), Check::AlreadyDone);
        // Unpair of a blocked server: no card holds (it would lift the block).
        assert!(matches!(check_unpair(&ctx(UNPAIR_ACTION, "peer")), Check::Moved(_)));
    });
}

#[test]
fn a_member_login_cannot_allow_it() {
    with_temp_home(|| {
        k2_core::connect_users::add_user("fpm", "password-for-fpm-9").expect("user");
        let (_, fp) = pin_trusted("peer");
        let who = Answerer::Login { user: "fpm".into(), role: "member".into() };
        assert!(matches!(apply_unpair(&ctx(UNPAIR_ACTION, "peer"), &who, None), Applied::Refused { .. }));
        assert_eq!(PeerStore::load().unwrap().get(&fp).unwrap().trust, PeerTrust::Trusted, "nothing changed");
    });
}
