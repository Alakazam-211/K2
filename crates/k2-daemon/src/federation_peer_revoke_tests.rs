//! Unpair, block and unblock (0.47.2): the store change, what is cut at
//! once, and the next request refused. One temp HOME per test.

use super::*;
use crate::test_support::with_temp_home;
use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};

fn key() -> rcgen::KeyPair {
    rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("key")
}

/// Pin `k` as a trusted server with `inbound`, under `sub`. Its fingerprint.
fn pin_trusted(k: &rcgen::KeyPair, sub: &str) -> String {
    let fp = PeerStore::transact(|s| {
        let fp = s.upsert(FederationPeer::pin("peer", sub, k.public_key_pem())?);
        s.set_trust(&fp, PeerTrust::Trusted);
        s.grant(&fp, "inbound");
        Ok::<_, String>((fp, true))
    })
    .expect("io")
    .expect("pin");
    fp
}

/// A workspace this server lists to peers, whose agent is `bob`.
fn workspace() -> String {
    let path = std::env::temp_dir().join(format!("k2-fpr-{}", uuid::Uuid::new_v4().simple())).to_string_lossy().into_owned();
    let persona = k2_core::workspace::agent_identity::workspace_agent_md_path(&path);
    std::fs::create_dir_all(persona.parent().unwrap()).unwrap();
    std::fs::write(&persona, "---\nname: bob\n---\n# bob\n").unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, agents_can_create_connections) VALUES (?1, 'fpr-ws', ?2, 1)",
        rusqlite::params![id, path],
    )
    .unwrap();
    id
}

/// A message from `corvina` on the server holding `k`, to `bob`.
fn sealed_from(k: &rcgen::KeyPair, ws_id: &str, text: &str) -> Vec<u8> {
    let signal = AgentSignal::new(
        AgentAddress::Agent { workspace: WorkspaceId("src".into()), name: "corvina".into() },
        AgentAddress::Agent { workspace: WorkspaceId(ws_id.into()), name: "bob".into() },
        SignalKind::Msg { text: text.into() },
    );
    federation::seal(&signal, k, "peer", 8).expect("seal")
}

/// A message this server queued for the server `fp`.
fn queue_to(fp: &str, text: &str) {
    let local = federation::identity::load_or_create().expect("local key");
    let signal = AgentSignal::new(
        AgentAddress::Agent { workspace: WorkspaceId("me".into()), name: "me".into() },
        AgentAddress::Agent { workspace: WorkspaceId("there".into()), name: "bob".into() },
        SignalKind::Msg { text: text.into() },
    );
    let bytes = federation::seal(&signal, &local, "peer", 8).expect("seal");
    outbox::enqueue(fp, &bytes).expect("enqueue");
}

fn code_of(r: &CliResponse) -> String {
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("not JSON ({e}): {}", r.body));
    v.pointer("/error/code").or_else(|| v.get("code")).and_then(Value::as_str).unwrap_or_else(|| panic!("no code: {}", r.body)).to_string()
}

fn audit(event: &str) -> Vec<Value> {
    k2_core::auth_audit::read_all().expect("audit").into_iter().filter(|e| e["event"] == event).collect()
}

fn body(peer: &str) -> Vec<u8> {
    json!({ "peer": peer }).to_string().into_bytes()
}

#[test]
fn unpair_removes_the_server_and_its_next_request_is_refused() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        k2_core::app_settings::update(json!({ "allowRemoteInstruct": false })).expect("settings");
        let ws = workspace();
        let k = key();
        let fp = pin_trusted(&k, "peer");
        let before = crate::federation_routes::handle_inbound(&sealed_from(&k, &ws, "before"));
        assert_eq!(before.status, "200 OK", "paired: the gate passes: {}", before.body);

        let r = handle(Verb::Unpair, Some("owner-token"), &body("peer"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!((v["action"].as_str(), v["trust"].as_str(), v["changed"].as_bool()), (Some("unpair"), Some("unpaired"), Some(true)), "{v}");
        assert!(PeerStore::load().unwrap().get(&fp).is_none(), "the row is gone");

        let after = crate::federation_routes::handle_inbound(&sealed_from(&k, &ws, "after"));
        assert_eq!((after.status, code_of(&after).as_str()), ("403 Forbidden", "unknown_peer"), "{}", after.body);
        assert!(after.body.contains("not paired"), "the refusal says why in words: {}", after.body);

        let lines = audit("federation-peer-unpair");
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0]["user"], "owner-token", "{lines:?}");
        let host = v["peer"]["host"].as_str().expect("the host").to_string();
        assert!(host.starts_with("peer"), "{v}");
        assert!(lines[0]["outcome"].as_str().unwrap().starts_with(&format!("ok peer={host} fp={}", &fp[..16])), "{lines:?}");

        // Asked again: nothing to unpair.
        let r = handle(Verb::Unpair, Some("owner-token"), &body("peer"));
        assert_eq!((r.status, code_of(&r).as_str()), ("404 Not Found", "peer_not_found"), "{}", r.body);
    });
}

#[test]
fn a_block_survives_a_re_pair_attempt_and_unblock_restores() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        k2_core::app_settings::update(json!({ "allowRemoteInstruct": false })).expect("settings");
        let ws = workspace();
        let k = key();
        let fp = pin_trusted(&k, "peer");

        let r = handle(Verb::Block, Some("user:ann"), &body(&fp[..12]));
        assert_eq!(r.status, "200 OK", "a fingerprint prefix names it: {}", r.body);
        let p = PeerStore::load().unwrap().get(&fp).cloned().expect("a block keeps the row");
        assert_eq!(p.trust, PeerTrust::Blocked);
        assert_eq!(p.block.as_ref().map(|b| b.by.as_str()), Some("user:ann"));

        let refused = crate::federation_routes::handle_inbound(&sealed_from(&k, &ws, "blocked"));
        assert_eq!((refused.status, code_of(&refused).as_str()), ("403 Forbidden", "not_trusted"), "{}", refused.body);

        // Pairing again, both codes: v1 keeps the row as it is; v2 refuses.
        let v1 = crate::federation_routes::handle_pair_request(
            json!({ "label": "peer", "subdomain": "peer", "public_key_pem": k.public_key_pem() }).to_string().as_bytes(),
        );
        assert_ne!(v1.status, "200 OK", "{}", v1.body);
        let offer = k2_core::federation::pairing_v2::init(&k.public_key_pem(), "peer", "peer", "", chrono::Utc::now()).expect("offer");
        let v2 = crate::federation_routes::handle_pair_v2_respond(json!({ "offer": offer }).to_string().as_bytes());
        assert_eq!((v2.status, code_of(&v2).as_str()), ("403 Forbidden", "blocked"), "{}", v2.body);
        assert_eq!(PeerStore::load().unwrap().get(&fp).unwrap().trust, PeerTrust::Blocked, "still blocked after the re-pair attempt");

        // Unpairing a blocked server would lift the block: refused.
        let r = handle(Verb::Unpair, Some("owner-token"), &body("peer"));
        assert_eq!((r.status, code_of(&r).as_str()), ("409 Conflict", "peer_blocked"), "{}", r.body);

        let r = handle(Verb::Unblock, Some("owner-token"), &body("peer"));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(PeerStore::load().unwrap().get(&fp).unwrap().trust, PeerTrust::Trusted, "unblock gives back the trust before");
        let back = crate::federation_routes::handle_inbound(&sealed_from(&k, &ws, "back"));
        assert_eq!(back.status, "200 OK", "{}", back.body);
        assert_eq!(audit("federation-peer-block").len(), 1);
        assert_eq!(audit("federation-peer-unblock").len(), 1);
    });
}

#[test]
fn queued_messages_to_the_server_are_refused_at_once() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        let k = key();
        let fp = pin_trusted(&k, "peer");
        queue_to(&fp, "one");
        queue_to(&fp, "two");
        let r = handle(Verb::Block, Some("owner-token"), &body("peer"));
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["queuedRefused"], 2, "{v}");
        assert!(outbox::list_for_peer_ordered(&fp).is_empty(), "nothing stays queued");
        let dead = outbox::list_dead_for_peer(&fp);
        assert_eq!(dead.len(), 2);
        let host = v["peer"]["host"].as_str().expect("the host");
        let want = format!("refused_here: {host} was blocked by owner-token");
        assert!(dead.iter().all(|d| d.reason == want), "{dead:?}");
        assert!(audit("federation-peer-block")[0]["outcome"].as_str().unwrap().contains("queuedRefused=2"));
    });
}

/// A message queued after the block (a send that raced it) is refused by
/// the next drain, never dialed.
#[test]
fn the_drain_refuses_a_blocked_or_unpaired_servers_queue() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        let k = key();
        let fp = pin_trusted(&k, "peer");
        handle(Verb::Block, Some("owner-token"), &body("peer"));
        queue_to(&fp, "late");
        assert_eq!(crate::federation_drain::drain_peer(&fp), crate::federation_drain::DrainOutcome::Drained { delivered: 0, dead_lettered: 1 });
        assert_eq!(outbox::list_dead_for_peer(&fp)[0].reason, "refused_here: peer_blocked");

        let k2 = key();
        let fp2 = pin_trusted(&k2, "other");
        handle(Verb::Unpair, Some("owner-token"), &body("other"));
        queue_to(&fp2, "late");
        assert_eq!(crate::federation_drain::drain_peer(&fp2), crate::federation_drain::DrainOutcome::Drained { delivered: 0, dead_lettered: 1 });
        assert_eq!(outbox::list_dead_for_peer(&fp2)[0].reason, "refused_here: peer_not_paired");
    });
}

/// In flight: a drain run that is dialing when the block lands stops at
/// once; the rest is refused, never dialed.
#[test]
fn a_drain_in_flight_stops_dialing_when_the_server_is_blocked() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
        let k = key();
        let fp = pin_trusted(&k, "peer");
        for t in ["a", "b", "c"] {
            queue_to(&fp, t);
        }
        let dials = std::cell::Cell::new(0);
        let out = crate::federation_drain::drain_peer_with(&fp, |base, bytes| {
            drain_dial_with(&fp, base, bytes, |_, _| {
                dials.set(dials.get() + 1);
                // The block lands while the first message is on the wire.
                let r = handle(Verb::Block, Some("owner-token"), &body("peer"));
                assert_eq!(r.status, "200 OK", "{}", r.body);
                Ok((200, json!({ "delivered": true }).to_string()))
            })
        });
        assert_eq!(dials.get(), 1, "nothing is dialed after the block");
        assert!(matches!(out, crate::federation_drain::DrainOutcome::Stalled { delivered: 1, .. }), "{out:?}");
        // What `drain_peer` runs as the drain stops: the rest is refused,
        // and the message that was on the wire is never recorded refused.
        assert_eq!(refuse_drain(&fp), Some(crate::federation_drain::DrainOutcome::Drained { delivered: 0, dead_lettered: 2 }));
        assert!(outbox::list_for_peer_ordered(&fp).is_empty(), "the rest is refused");
        assert_eq!(outbox::list_dead_for_peer(&fp).len(), 2);
    });
}

/// In flight: a send's next try after the block is not made.
#[test]
fn a_send_in_flight_makes_no_further_try_once_blocked() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        let k = key();
        let fp = pin_trusted(&k, "peer");
        handle(Verb::Block, Some("owner-token"), &body("peer"));
        let local = federation::identity::load_or_create().unwrap();
        let bytes = sealed_from(&local, "there", "x");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        // Port 9 (discard) is never dialed: the cut comes first.
        let err = crate::federation_routes::post_with_retries("http://127.0.0.1:9", &bytes, &local, &fp, deadline).expect_err("refused");
        assert!(err.failed.last.contains("peer_blocked"), "{err:?}");
        assert!(!err.may_have_arrived, "{err:?}");
        // Unpaired while sending: the same.
        let k2 = key();
        let fp2 = pin_trusted(&k2, "other");
        handle(Verb::Unpair, Some("owner-token"), &body("other"));
        let err = crate::federation_routes::post_with_retries("http://127.0.0.1:9", &bytes, &local, &fp2, deadline).expect_err("refused");
        assert!(err.failed.last.contains("peer_not_paired"), "{err:?}");
        // A key this server never pinned is not cut here (the caller's own gate decides).
        assert!(send_cut("never-pinned").is_none());
    });
}

/// In flight: an inbound message that passed the gate before the block
/// is refused before delivery.
#[test]
fn inbound_cut_refuses_after_the_gate() {
    with_temp_home(|| {
        let k = key();
        let fp = pin_trusted(&k, "peer");
        assert!(inbound_cut(&fp).is_none(), "a trusted server passes");
        handle(Verb::Block, Some("owner-token"), &body("peer"));
        let r = inbound_cut(&fp).expect("blocked: cut");
        assert_eq!((r.status, code_of(&r).as_str()), ("403 Forbidden", "peer_blocked"));
        handle(Verb::Unblock, Some("owner-token"), &body("peer"));
        handle(Verb::Unpair, Some("owner-token"), &body("peer"));
        assert_eq!(code_of(&inbound_cut(&fp).expect("unpaired: cut")), "peer_not_paired");
    });
}

#[test]
fn a_send_to_a_blocked_server_says_it_is_blocked() {
    with_temp_home(|| {
        k2_core::db::init_for_tests();
        let k = key();
        pin_trusted(&k, "peer");
        handle(Verb::Block, Some("owner-token"), &body("peer"));
        let r = crate::federation_routes::handle_send(json!({ "to": "peer::ws::bob", "text": "hi" }).to_string().as_bytes());
        assert_eq!((r.status, code_of(&r).as_str()), ("403 Forbidden", "peer_blocked"), "{}", r.body);
        assert!(r.body.contains("connections unblock"), "{}", r.body);
    });
}

#[test]
fn only_the_owner_or_an_admin_changes_it() {
    with_temp_home(|| {
        let k = key();
        let fp = pin_trusted(&k, "peer");
        for verb in [Verb::Unpair, Verb::Block, Verb::Unblock] {
            let r = handle(verb, None, &body("peer"));
            assert_eq!((r.status, code_of(&r).as_str()), ("403 Forbidden", "owner_only"), "{verb:?}: {}", r.body);
        }
        assert_eq!(PeerStore::load().unwrap().get(&fp).unwrap().trust, PeerTrust::Trusted, "a refusal changes nothing");
        assert!(audit("federation-peer-block").is_empty() && audit("federation-peer-unpair").is_empty());
    });
}

#[test]
fn a_name_two_servers_share_is_refused_with_both() {
    with_temp_home(|| {
        let (a, b) = (key(), key());
        pin_trusted(&a, "same");
        pin_trusted(&b, "same");
        let r = handle(Verb::Block, Some("owner-token"), &body("same"));
        assert_eq!((r.status, code_of(&r).as_str()), ("409 Conflict", "peer_ambiguous"), "{}", r.body);
        let r = handle(Verb::Block, Some("owner-token"), &body("abc"));
        assert_eq!(code_of(&r), "peer_not_found", "a short prefix names nothing: {}", r.body);
        let r = handle(Verb::Block, Some("owner-token"), &body(""));
        assert_eq!(code_of(&r), "bad_args", "{}", r.body);
    });
}

#[test]
fn a_saved_connection_shows_blocked_and_unpaired() {
    with_temp_home(|| {
        let k = key();
        let fp = pin_trusted(&k, "peer");
        assert_eq!(k2_core::connections::remote_peer_state(Some(&fp), "peer.k2.dev"), None);
        handle(Verb::Block, Some("owner-token"), &body("peer"));
        assert_eq!(k2_core::connections::remote_peer_state(Some(&fp), "peer.k2.dev"), Some("blocked"));
        handle(Verb::Unblock, Some("owner-token"), &body("peer"));
        handle(Verb::Unpair, Some("owner-token"), &body("peer"));
        assert_eq!(k2_core::connections::remote_peer_state(Some(&fp), "peer.k2.dev"), Some("unpaired"));
        assert_eq!(k2_core::connections::remote_peer_state(None, "never.example"), Some("unpaired"));
    });
}
