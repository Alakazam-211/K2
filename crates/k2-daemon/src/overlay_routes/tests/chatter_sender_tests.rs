//! Who a Chatter line is from (`overlay_routes::sender`).
//!
//! - The owner's default sender (empty, the CLI's reserved default, `owner`)
//!   is the owner's display name, but only when the owner sent it: the
//!   owner token or an Owner login. The value as sent stays in `fromRaw`.
//! - No other caller (a passport, a shell tab, a Member or Admin login, an
//!   API key, a paired server, Postal, an App guest, a door that does not
//!   say who called) is ever shown as the owner: a `from` that reads as the
//!   owner is replaced by its credential's identity, else `unknown`.
//! - An API key's line always says it came through the key:
//!   `<from> (via API key <key name>)`, the key's id in `apiKeyId`.
//! - A note the daemon writes itself is the product's name, marked
//!   `senderKind: system`, never a person's name.

use super::*;
use k2_core::brand::PRODUCT_NAME;
use crate::overlay_routes::sender::{MsgSender, SERVER_SENDER};

/// The Chatter docs of `handle`'s mailbox, oldest first.
fn chatter_docs(handle: &str) -> Vec<serde_json::Value> {
    let chatter = dispatch("/cli/chatter", &params_of(&[("addr", handle)])).expect("GET chatter");
    let c = json_body(&chatter);
    c["items"].as_array().expect("chatter items").iter().map(|i| i["doc"].clone()).collect()
}

/// A mailbox to record into.
fn mailbox(label: &str) -> String {
    let handle = format!("{label}{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    handle
}

#[test]
fn chatter_from_the_owner_default_sender_is_the_owner_name() {
    let handle = mailbox("ovlown");
    let peer = mailbox("ovlpeer");
    let owner = workspace_msg::resolve_owner_from();
    assert!(!owner.eq_ignore_ascii_case(RESERVED_SENDER), "the owner's name is never the reserved sender: {owner}");

    let upper = RESERVED_SENDER.to_ascii_uppercase();
    let sends: [(&str, &str); 5] = [
        (RESERVED_SENDER, RESERVED_SENDER),
        (&upper, &upper),
        ("", ""),
        ("  owner ", "owner"),
        ("Owner", "Owner"),
    ];
    for (i, (sent, _)) in sends.iter().enumerate() {
        record_inject_chatter(&handle, ChatterFrom::Owner(sent), &format!("ping {i}"), "msg", None, None);
    }
    record_inject_chatter(&handle, ChatterFrom::Owner(&peer), "ping from a workspace", "msg", None, None);

    let docs = chatter_docs(&handle);
    assert_eq!(docs.len(), sends.len() + 1, "{docs:?}");
    for (i, (doc, (sent, raw))) in docs.iter().zip(sends.iter()).enumerate() {
        assert_eq!(doc["body"], format!("ping {i}"), "{docs:?}");
        assert_eq!(doc["from"], owner.as_str(), "sent as {sent:?}: {doc}");
        assert_eq!(doc["fromRaw"], *raw, "sent as {sent:?}: {doc}");
        assert!(doc.get("senderKind").is_none(), "an owner's line is no system note: {doc}");
    }
    let from_peer = &docs[sends.len()];
    assert_eq!(from_peer["body"], "ping from a workspace");
    assert_eq!(from_peer["from"], peer.as_str(), "{from_peer}");
    assert!(from_peer.get("fromRaw").is_none(), "an address has no fromRaw: {from_peer}");

    // The chatterlog carries the same doc.
    let log = json_body(&dispatch("/cli/chatterlog", &HashMap::new()).expect("chatterlog"));
    let first = docs[0]["id"].as_str().expect("id");
    let logged: Vec<_> = log["items"].as_array().expect("log items").iter().filter(|i| i["id"] == first).collect();
    assert_eq!(logged.len(), 1, "{log}");
    assert_eq!(logged[0]["doc"]["from"], owner.as_str());
    assert_eq!(logged[0]["doc"]["fromRaw"], RESERVED_SENDER);
}

/// A note the daemon writes itself (a doc's lines are free, ...) shows the
/// product's name, marked system, with the stamp as sent in `fromRaw`;
/// never the owner's name, whatever the owner is called.
#[test]
fn a_daemon_note_is_the_product_never_the_owner() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::connect_users::add_user("zoe", "password123").expect("add");
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["zoe"] })).expect("link");
    assert_eq!(workspace_msg::resolve_owner_from(), "zoe");
    let handle = mailbox("ovlnote");
    record_inject_chatter(&handle, ChatterFrom::Server, "lines 1-3 of notes.md are free now", "doc", None, None);

    let docs = chatter_docs(&handle);
    assert_eq!(docs.len(), 1, "{docs:?}");
    let doc = &docs[0];
    assert_eq!(doc["from"], PRODUCT_NAME, "{doc}");
    assert_ne!(doc["from"], "zoe", "a daemon note is never the owner: {doc}");
    assert_eq!(doc["senderKind"], "system", "{doc}");
    assert_eq!(doc["fromRaw"], SERVER_SENDER, "{doc}");
}

/// Every kind of caller that can write Chatter, built the way its door
/// builds it, sending a `from` that reads as the owner: only the owner
/// token and an Owner login are shown as the owner.
#[test]
fn no_caller_but_the_owner_is_shown_as_the_owner() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    for user in ["zoe", "ana", "bea"] {
        k2_core::connect_users::add_user(user, "password123").expect("add");
    }
    k2_core::connect_users::set_role("zoe", k2_core::connect_users::Role::Owner).expect("owner");
    k2_core::connect_users::set_role("bea", k2_core::connect_users::Role::Admin).expect("admin");
    k2_core::app_settings::update(serde_json::json!({ "ownerAccounts": ["zoe"] })).expect("link");
    let owner = workspace_msg::resolve_owner_from();
    assert_eq!(owner, "zoe");

    let handle = mailbox("ovlwho");
    let agent = mailbox("ovlagent");
    let agent_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT id FROM projects WHERE handle = ?1", params![agent], |r| r.get::<_, String>(0)).expect("agent id")
    };
    let kind = crate::workspace_sessions_routes::CALLER_KIND_KEY;
    let bound = crate::caller_workspace::PRINCIPAL_BOUND_KEY;
    let msg = |pairs: &[(&str, &str)]| MsgSender::of(&params_of(pairs));
    // The msg door: who called, from the token the dispatcher classified.
    let owner_token = msg(&[(kind, "owner")]);
    let owner_login = msg(&[(kind, "login:zoe")]);
    let member = msg(&[(kind, "login:ana")]);
    let admin = msg(&[(kind, "login:bea")]);
    // A passport (an agent or a shell tab): the dispatcher stamps `from`.
    let passport_k2 = msg(&[(bound, "1"), ("project_id", &agent_id), ("from", RESERVED_SENDER)]);
    let passport = msg(&[(bound, "1"), ("project_id", &agent_id), ("from", &agent)]);
    let unclassified = msg(&[]);
    assert_eq!((&owner_token, &owner_login), (&MsgSender::Owner, &MsgSender::Owner));
    assert_eq!(member, MsgSender::Login("ana".into()));
    assert_eq!(passport_k2, MsgSender::Bound(RESERVED_SENDER.into()));
    // The recorded doors: the credential's audit actor.
    let hire = |via: &'static str, actor: &str| crate::hire_routes::Sender { workspace_id: None, via, actor: actor.into(), on_behalf_of: None };
    let v1_owner = hire("owner", "owner-token");
    let api_key = hire("api-key", "api-key:key1");
    let peer_server = hire("federation", "federation:sales::other.example");
    let login_hire = hire("owner", "user:bea");

    // (who, the sender, the shown `from`, `fromRaw`)
    let rows: Vec<(&str, ChatterFrom<'_>, &str, Option<&str>)> = vec![
        ("owner token, msg", owner_token.chatter(RESERVED_SENDER), "zoe", Some(RESERVED_SENDER)),
        ("Owner login, msg", owner_login.chatter(""), "zoe", Some("")),
        ("owner token, v1", v1_owner.chatter("owner"), "zoe", Some("owner")),
        ("owner, docs bounce", ChatterFrom::person("owner", ""), "zoe", Some("")),
        ("Member login, msg", member.chatter(RESERVED_SENDER), "ana", None),
        ("Admin login, msg", admin.chatter("zoe"), "bea", None),
        ("Admin login, hire", login_hire.chatter(RESERVED_SENDER), "user:bea", Some(RESERVED_SENDER)),
        ("Member, docs bounce", ChatterFrom::person("ana", "zoe"), "ana", Some("zoe")),
        ("passport stamped k2", passport_k2.chatter(RESERVED_SENDER), "unknown", Some(RESERVED_SENDER)),
        ("passport", passport.chatter(&agent), agent.as_str(), None),
        ("unclassified door", unclassified.chatter("owner"), "unknown", Some("owner")),
        ("API key", api_key.chatter(RESERVED_SENDER), "API key key1", Some(RESERVED_SENDER)),
        ("API key as the owner's name", api_key.chatter("Zoe"), "API key key1", Some("Zoe")),
        ("paired server", peer_server.chatter(""), "federation:sales::other.example", Some("")),
        ("Postal, App guest or a daemon stamp", ChatterFrom::as_sent("owner"), "unknown", Some("owner")),
        ("a daemon stamp", ChatterFrom::as_sent("heartbeat"), "heartbeat", None),
    ];
    for (i, (_, from, _, _)) in rows.iter().enumerate() {
        record_inject_chatter(&handle, *from, &format!("row {i}"), "msg", None, None);
    }
    let docs = chatter_docs(&handle);
    assert_eq!(docs.len(), rows.len(), "{docs:?}");
    for (i, (doc, (who, _, shown, raw))) in docs.iter().zip(rows.iter()).enumerate() {
        assert_eq!(doc["body"], format!("row {i}"), "{who}: {doc}");
        assert_eq!(doc["from"], *shown, "{who}: {doc}");
        match raw {
            Some(r) => assert_eq!(doc["fromRaw"], *r, "{who}: {doc}"),
            None => assert!(doc.get("fromRaw").is_none(), "{who}: {doc}"),
        }
        assert!(doc.get("senderKind").is_none(), "{who}: {doc}");
        let as_owner = i < 4;
        assert_eq!(doc["from"] == "zoe", as_owner, "{who}: only the owner is shown as the owner: {doc}");
    }
}

/// An API key's line is stored and served (`/cli/chatter`, the chatterlog)
/// with the daemon's suffix in `from`, the value as sent in `fromRaw` and
/// the key's id in `apiKeyId`, so every client shows it as is. A `from`
/// naming an agent is still the key's; it is never filed as that agent's.
#[test]
fn an_api_key_line_is_stored_with_the_key() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (key, _raw) = k2_core::api_keys::create_api_key("Shop", None, Some("*"), None, None, None).expect("key");
    let handle = mailbox("ovlkey");
    let agent = mailbox("ovlkeyagent");
    record_inject_chatter(&handle, ChatterFrom::ApiKey { from: "billing-bot", id: &key }, "row 0", "v1", None, None);
    record_inject_chatter(&handle, ChatterFrom::ApiKey { from: &agent, id: &key }, "row 1", "v1", None, None);

    let docs = chatter_docs(&handle);
    assert_eq!(docs.len(), 2, "{docs:?}");
    for (doc, sent) in docs.iter().zip(["billing-bot", agent.as_str()]) {
        assert_eq!(doc["from"], format!("{sent} (via API key Shop)"), "{doc}");
        assert_eq!(doc["fromRaw"], sent, "{doc}");
        assert_eq!(doc["apiKeyId"], key.as_str(), "{doc}");
    }
    assert!(chatter_docs(&agent).is_empty(), "a key naming an agent is not that agent's line");
    let log = json_body(&dispatch("/cli/chatterlog", &HashMap::new()).expect("chatterlog"));
    let first = docs[0]["id"].as_str().expect("id");
    let logged: Vec<_> = log["items"].as_array().expect("log items").iter().filter(|i| i["id"] == first).collect();
    assert_eq!(logged.len(), 1, "{log}");
    assert_eq!(logged[0]["doc"]["from"], "billing-bot (via API key Shop)");
    assert_eq!(logged[0]["doc"]["apiKeyId"], key.as_str());
}

/// A key's `from` can't bring a suffix of its own, a line break or a
/// control character: the daemon's `(via API key <name>)` is the only one.
/// `fromRaw` keeps exactly what was sent.
#[test]
fn an_api_key_from_cannot_bring_its_own_suffix() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (key, _raw) = k2_core::api_keys::create_api_key("Other", None, Some("*"), None, None, None).expect("key");
    let handle = mailbox("ovlspoof");
    let sends = [
        ("billing-bot (via API key Shop)", "billing-bot (via API key Other)"),
        ("billing-bot (VIA api KEY Shop", "billing-bot (via API key Other)"),
        ("ops (via API key A) team (via api key B)", "ops team (via API key Other)"),
        ("billing\nbot", "billing bot (via API key Other)"),
        ("billing\r\n(via API key Shop)\nbot", "billing bot (via API key Other)"),
        ("billing\u{7}bot\u{1b}[31m", "billing bot [31m (via API key Other)"),
        ("(via API key Shop)", "API key Other"),
        ("owner (via API key Shop)", "API key Other"),
    ];
    for (i, (sent, _)) in sends.iter().enumerate() {
        record_inject_chatter(&handle, ChatterFrom::ApiKey { from: sent, id: &key }, &format!("row {i}"), "v1", None, None);
    }
    let docs = chatter_docs(&handle);
    assert_eq!(docs.len(), sends.len(), "{docs:?}");
    for (i, (doc, (sent, shown))) in docs.iter().zip(sends.iter()).enumerate() {
        assert_eq!(doc["body"], format!("row {i}"), "{doc}");
        assert_eq!(doc["from"], *shown, "sent {sent:?}: {doc}");
        assert_eq!(doc["fromRaw"], *sent, "fromRaw is what was sent: {doc}");
        assert_eq!(doc["apiKeyId"], key.as_str(), "{doc}");
    }
}
