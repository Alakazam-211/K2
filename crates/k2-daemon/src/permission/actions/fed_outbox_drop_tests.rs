//! `fed.outbox.drop` (0.47.1) on the real routes: an agent asks through
//! `/cli/permission/request`, a person answers through
//! `POST /cli/thread/answer`, and Allow runs the drop route's own drop as
//! that person. Federation is on for these tests (`K2_FEDERATION=1`).

use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
use k2_core::connect_users::Role;
use k2_core::federation::{self, outbox, FederationPeer, PeerStore, PeerTrust};
use k2_core::permission::request::RequestState;
use serde_json::{json, Value};

use super::super::held::tests::{answer_as, ask, ask_ok, ask_refused, below_floor, card_of, id_of, last_turn, login, row, seed, view};

const ACTION: &str = "fed.outbox.drop";

fn pin_trusted() -> String {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut store = PeerStore::load().unwrap_or_default();
    let fp = store.upsert(FederationPeer::pin("card-peer", "card-peer", key.public_key_pem()).unwrap());
    store.set_trust(&fp, PeerTrust::Trusted);
    store.save().unwrap();
    fp
}

/// One queued message to `bob` on `fp`, sent by workspace `from` (a
/// `peer:` id is the owner's own send, as `handle_send` writes it); its
/// msg_uuid.
fn queue(fp: &str, from: &str) -> String {
    let key = federation::identity::load_or_create().unwrap();
    let signal = AgentSignal::new(
        AgentAddress::Agent { workspace: WorkspaceId(from.into()), name: "alice".into() },
        AgentAddress::Agent { workspace: WorkspaceId("ws-far".into()), name: "bob".into() },
        SignalKind::Msg { text: "queued".into() },
    );
    let bytes = federation::seal(&signal, &key, "card-peer", 8).unwrap();
    let env: federation::FederationEnvelope = serde_json::from_slice(&bytes).unwrap();
    outbox::enqueue(fp, &bytes).unwrap();
    env.payload.msg_uuid
}

fn audit(id: &str) -> Vec<Value> {
    k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .filter(|e| e["event"] == crate::federation_outbox::DROP_AUDIT && e["outcome"].as_str().unwrap_or("").contains(id))
        .collect()
}

/// An Admin-floor, one-click card whose words name the message and what
/// approving does, with where it goes and how long it waited; an id that
/// is no queued message is no card; federation off, nothing asks.
#[test]
fn the_card_names_the_message_and_where_it_goes() {
    let _db = k2_core::db::scoped_for_test();
    use k2_core::permission::catalog::{Direction, Floor, Grant, Proof};
    let r = super::super::find(ACTION).expect("fed.outbox.drop registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant, r.spec.direction), (Floor::Admin, Proof::Click, Grant::OneTime, Direction::Tighten));
    assert!(crate::routes::route_policy::lookup(crate::federation_outbox::DROP_ROUTE).and_then(|x| x.post).is_some(), "the route the card stands in for");
    assert!(crate::permission::walls::V1_ACTIONS.contains(&ACTION));

    let _home = crate::test_support::TempHome::new();
    let _fed = k2_core::test_env::EnvVar::set("K2_FEDERATION", "1");
    let ws = seed("fod");
    let fp = pin_trusted();
    let id = queue(&fp, &ws.id);

    let hint = ask_refused(&ws, ACTION, json!({ "id": "00000000-none" }));
    assert_eq!(hint, "no queued message 00000000-none: it was delivered or already left the queue");
    let v = ask_ok(&ws, ACTION, json!({ "id": id }));
    let vw = view(&ws, &card_of(&v));
    assert_eq!(vw["setting"], "This server's outbox to other servers", "{vw}");
    assert_eq!(vw["whatChanges"], format!("Take message {id} out of this server's outbox to other servers."), "{vw}");
    assert_eq!(vw["approvers"]["floor"], "admin", "{vw}");
    let values: Vec<(String, String)> = vw["values"]
        .as_array()
        .expect("values")
        .iter()
        .map(|kv| (kv["key"].as_str().unwrap().to_string(), kv["value"].as_str().unwrap().to_string()))
        .collect();
    assert!(values.iter().any(|(k, v)| k == "to server" && v.contains("card-peer")), "{values:?}");
    assert!(values.iter().any(|(k, v)| k == "waiting" && v.ends_with(" min")), "{values:?}");

    // A Member is below the card's floor.
    let member = login("fom", Role::Member);
    below_floor(answer_as(&member, &ws, &card_of(&v), json!({ "answer": "Allow" })), "admin");
    assert_eq!(outbox::list_for_peer(&fp).len(), 1, "nothing dropped");

    drop(_fed);
    let _off = k2_core::test_env::EnvVar::remove("K2_FEDERATION");
    if !k2_core::federation::enabled() {
        assert!(ask_refused(&ws, ACTION, json!({ "id": id })).contains("Connect agents across servers is off"));
    }
}

/// Deny changes nothing; Allow drops it as the person who tapped, recorded
/// with who asked; a message that left the queue before the click is stale
/// and nothing is dropped.
#[test]
fn allow_drops_it_deny_changes_nothing_and_a_gone_message_is_stale() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _fed = k2_core::test_env::EnvVar::set("K2_FEDERATION", "1");
    let ws = seed("foa");
    let fp = pin_trusted();
    let id = queue(&fp, &ws.id);

    let v = ask_ok(&ws, ACTION, json!({ "id": id }));
    let (s, a) = answer_as("owner", &ws, &card_of(&v), json!({ "answer": "Deny", "reason": "keep it" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Denied);
    assert_eq!(outbox::list_for_peer(&fp).len(), 1, "deny drops nothing");
    assert!(audit(&id).is_empty());

    // Allow, asked by another agent (the first is blocked from asking again
    // right after its deny).
    // Its own message (the first one leaves the queue, so nothing is behind
    // it and no drain is kicked).
    let ws2 = seed("fob");
    outbox::remove(&outbox::find_queued(&id).expect("queued").path);
    let id = queue(&fp, &ws2.id);
    let v = ask_ok(&ws2, ACTION, json!({ "id": id }));
    let (s, a) = answer_as("owner", &ws2, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Approved, "{a}");
    assert!(outbox::list_for_peer(&fp).is_empty(), "dropped");
    let dead = outbox::list_dead_for_peer(&fp);
    let asked_by = format!("agent:{}", ws2.handle);
    assert_eq!(dead[0].reason, format!("dropped by owner-token (asked by {asked_by} on a permission card)"));
    let lines = audit(&id);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["outcome"], format!("msg={id} peer={fp} askedBy={asked_by} via=permission-card"), "{lines:?}");
    let turn = last_turn(&ws2);
    assert!(turn.contains(&format!("Message {id} is out of the outbox (kept as dead-lettered); nothing else is queued for that server.")), "{turn}");

    // Gone before the click: stale.
    let id2 = queue(&fp, &ws.id);
    let v = ask_ok(&ws, ACTION, json!({ "id": id2 }));
    let item = outbox::find_queued(&id2).expect("queued");
    outbox::remove(&item.path);
    let (s, a) = answer_as("owner", &ws, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    let r = row(&id_of(&v));
    assert_eq!(r.state, RequestState::Stale, "{a}");
    assert!(audit(&id2).is_empty(), "a stale card drops nothing");
}

/// The Kessel Steward's scope (0.47.2): on the card an agent drops only a
/// message its own workspace sent. Another workspace's message and the
/// owner's own send are refused `not_your_message` at the ask, and nothing
/// is dropped; its own message asks.
#[test]
fn an_agent_s_card_drops_only_its_own_message() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _fed = k2_core::test_env::EnvVar::set("K2_FEDERATION", "1");
    let ws = seed("foo");
    let other = seed("fot");
    let fp = pin_trusted();
    let theirs = queue(&fp, &other.id);
    let owners = queue(&fp, "peer:local");
    let mine = queue(&fp, &ws.id);

    for id in [&theirs, &owners] {
        let (s, v) = ask(&ws, ACTION, json!({ "id": id }));
        assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!(super::NOT_YOURS)), "{v}");
        let hint = v["error"]["hint"].as_str().expect("hint");
        assert!(hint.contains("an agent's card drops only its own messages"), "{hint}");
    }
    assert_eq!(outbox::list_for_peer(&fp).len(), 3, "nothing dropped");
    assert!(audit(&theirs).is_empty() && audit(&owners).is_empty());
    let v = ask_ok(&ws, ACTION, json!({ "id": mine }));
    assert_eq!(row(&id_of(&v)).state, RequestState::Pending);
}
