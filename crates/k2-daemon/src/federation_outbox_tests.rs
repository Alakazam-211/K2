//! The outbox's head-of-line rules (0.47.1, field report 12-06) and the
//! owner's surface: a permanent no leaves at once and the next message
//! goes; a no that may pass is tried again, then gives way; a peer that is
//! down holds its queue; the sender is told; `drop` is POST-only and the
//! owner's or an Admin's, and `GET /cli/federation/outbox` shows the head's
//! tries and last error.
//!
//! The drain runs with its dial handed in (`drain_peer_with`), so nothing
//! leaves this machine.

use k2_core::awareness::{AgentAddress, AgentSignal, SignalKind, WorkspaceId};
use k2_core::federation::{self, outbox, outbox_tries, FederationPeer, PeerStore, PeerTrust};
use serde_json::{json, Value};

use super::*;
use crate::federation_drain::{drain_peer_with, with_peer_claim, DrainOutcome};

/// A sending workspace on this server: `(id, path)`.
fn sender_ws(tag: &str) -> (String, std::path::PathBuf) {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    // Under the test's own HOME (a TempHome), so nothing is left behind.
    let path = std::path::PathBuf::from(std::env::var("HOME").expect("HOME")).join(format!("ws-{handle}"));
    std::fs::create_dir_all(&path).expect("workspace dir");
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, path.to_string_lossy()],
    )
    .expect("seed workspace");
    (id, path)
}

/// Pin a Trusted peer (`peer` subdomain); its fingerprint.
fn pin_trusted() -> String {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
    let mut store = PeerStore::load().unwrap_or_default();
    let fp = store.upsert(FederationPeer::pin("outbox-peer", "peer", key.public_key_pem()).unwrap());
    store.set_trust(&fp, PeerTrust::Trusted);
    store.grant(&fp, "inbound");
    store.save().unwrap();
    fp
}

/// Queue `text` from workspace `from` to agent `to` on `fp`, written `ago`
/// seconds back (the order key). Its msg_uuid.
fn queue(fp: &str, from: &str, to: &str, text: &str, ago: i64) -> String {
    let key = federation::identity::load_or_create().unwrap();
    let mut signal = AgentSignal::new(
        AgentAddress::Agent { workspace: WorkspaceId(from.into()), name: "alice".into() },
        AgentAddress::Agent { workspace: WorkspaceId("ws-far".into()), name: to.into() },
        SignalKind::Msg { text: text.into() },
    );
    signal.at = chrono::Utc::now() - chrono::Duration::seconds(ago);
    let bytes = federation::seal(&signal, &key, "peer", 8).unwrap();
    let env: federation::FederationEnvelope = serde_json::from_slice(&bytes).unwrap();
    outbox::enqueue(fp, &bytes).unwrap();
    env.payload.msg_uuid
}

/// The text of a dialed envelope.
fn text_of(bytes: &[u8]) -> String {
    let env: federation::FederationEnvelope = serde_json::from_slice(bytes).unwrap();
    match env.payload.signal.kind {
        SignalKind::Msg { text } => text,
        other => panic!("unexpected kind {other:?}"),
    }
}

const DELIVERED: &str = r#"{"delivered":true,"mode":"live"}"#;

fn live_failure(reason: &str) -> String {
    json!({ "delivered": false, "mode": "live", "result": { "success": false, "reason": reason } }).to_string()
}

fn queued_ids(fp: &str) -> Vec<String> {
    outbox::list_for_peer_ordered(fp).into_iter().map(|i| i.msg_uuid).collect()
}

fn notes(ws: &std::path::Path) -> Vec<String> {
    k2_core::inbox::list_root(ws)
        .into_iter()
        .map(|i| format!("{}\n{}", i.title, k2_core::inbox::read_by_id(ws, &i.id).expect("note")))
        .collect()
}

fn outbox_view() -> Value {
    let r = handle_outbox();
    assert_eq!(r.status, "200 OK", "{}", r.body);
    serde_json::from_str(&r.body).expect("json")
}

/// The 12-06 case: the head is refused for a reason trying again can't
/// change (no single agent by that name there: two names that differ only
/// by case). It is dead-lettered on that one try, the message behind it
/// delivers in the same pass, and the agent that sent it gets one inbox
/// note saying what, to whom and why.
#[test]
fn a_permanent_no_dead_letters_at_once_and_the_next_message_delivers() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
    let (ws, ws_path) = sender_ws("perm");
    let fp = pin_trusted();
    let stuck = queue(&fp, &ws, "sam", "hello Sam", 120);
    let next = queue(&fp, &ws, "bob", "hello Bob", 60);

    let mut dialed = Vec::new();
    let outcome = drain_peer_with(&fp, |_, bytes| {
        let t = text_of(bytes);
        dialed.push(t.clone());
        Ok((200, if t == "hello Sam" { live_failure("workspace_not_found") } else { DELIVERED.to_string() }))
    });
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 1, dead_lettered: 1 });
    assert_eq!(dialed, vec!["hello Sam", "hello Bob"], "in order, each once");
    assert!(queued_ids(&fp).is_empty(), "nothing left queued");
    let dead = outbox::list_dead_for_peer(&fp);
    assert_eq!(dead.len(), 1);
    assert_eq!((dead[0].msg_uuid.as_str(), dead[0].reason.as_str()), (stuck.as_str(), "not delivered: workspace_not_found"));
    assert_ne!(dead[0].msg_uuid, next);

    let n = notes(&ws_path);
    assert_eq!(n.len(), 1, "one note to the sender: {n:?}");
    assert!(n[0].contains("Not delivered: your message to"), "{}", n[0]);
    assert!(n[0].contains("To sam::"), "{}", n[0]);
    assert!(n[0].contains("\"hello Sam\""), "{}", n[0]);
    assert!(n[0].contains("Why: not delivered: workspace_not_found"), "{}", n[0]);
    assert!(n[0].contains("differ only by case"), "{}", n[0]);
    assert!(n[0].contains(&format!("Id: {stuck}")), "{}", n[0]);
}

/// Any 4xx that can't pass dead-letters on the one try and the queue goes
/// on (404 unknown_agent, 400); 408, 425 and 429 are a busy peer: the queue
/// waits and the message is not counted against.
#[test]
fn a_4xx_dead_letters_but_a_busy_peer_holds_the_queue() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
    let (ws, _) = sender_ws("4xx");
    let fp = pin_trusted();
    queue(&fp, &ws, "ghost", "one", 300);
    queue(&fp, &ws, "ghost", "two", 200);
    let ok = queue(&fp, &ws, "bob", "three", 100);
    let unknown = crate::federation_routes::unknown_agent_response().body;
    let outcome = drain_peer_with(&fp, |_, bytes| match text_of(bytes).as_str() {
        "one" => Ok((404, unknown.clone())),
        "two" => Ok((400, r#"{"error":"bad envelope"}"#.to_string())),
        _ => Ok((429, r#"{"error":"slow down"}"#.to_string())),
    });
    assert_eq!(outcome, DrainOutcome::Stalled { delivered: 0, dead_lettered: 2, remaining: 1 });
    assert_eq!(queued_ids(&fp), vec![ok.clone()], "429 keeps it queued");
    let item = outbox::list_for_peer(&fp).pop().unwrap();
    let t = outbox_tries::read(&item.path).expect("a try recorded");
    assert_eq!((t.tries, t.refusals), (1, 0), "a busy peer never counts against the message");
    assert!(t.last_error.contains("HTTP 429"), "{}", t.last_error);
    let mut reasons: Vec<String> = outbox::list_dead_for_peer(&fp).into_iter().map(|d| d.reason).collect();
    reasons.sort();
    assert_eq!(reasons, vec!["peer rejected: HTTP 400: bad envelope", "peer rejected: HTTP 404: unknown_agent"]);
}

/// A no that may pass (the agent there couldn't be started) keeps the head
/// queued and holds the rest, in order, and is counted. Past the rule
/// (5 such answers over at least an hour) it is dead-lettered with its last
/// error and the next message delivers in the same pass. Many answers in a
/// few minutes are not enough: the hour holds too.
#[test]
fn a_no_that_may_pass_is_retried_then_gives_way() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
    let (ws, ws_path) = sender_ws("pass");
    let fp = pin_trusted();
    let head = queue(&fp, &ws, "bob", "wake up", 120);
    let behind = queue(&fp, &ws, "carol", "after", 60);
    let answer = |bytes: &[u8]| -> Result<(u16, String), String> {
        Ok((200, if text_of(bytes) == "wake up" { live_failure("spawn_failed") } else { DELIVERED.to_string() }))
    };

    // Tried again and again within minutes: stays at the head.
    for n in 1..=7u32 {
        let outcome = drain_peer_with(&fp, |_, b| answer(b));
        assert_eq!(outcome, DrainOutcome::Stalled { delivered: 0, dead_lettered: 0, remaining: 2 }, "try {n}");
    }
    let head_path = outbox::list_for_peer_ordered(&fp)[0].path.clone();
    let t = outbox_tries::read(&head_path).expect("tries");
    assert_eq!((t.tries, t.refusals), (7, 7));
    assert_eq!(t.last_error, "2xx but undelivered: spawn_failed");
    assert_eq!(queued_ids(&fp), vec![head.clone(), behind.clone()], "in order, nothing overtakes it");

    // The head's tries and last error, in the owner's view.
    let v = outbox_view();
    let p = &v["peers"][0];
    assert_eq!(p["queued"], 2, "{v}");
    assert_eq!(p["head"]["msg_uuid"], head, "{v}");
    assert_eq!(p["head"]["to"], "bob", "{v}");
    assert_eq!((&p["head"]["tries"], &p["head"]["refusals"]), (&json!(7), &json!(7)), "{v}");
    assert_eq!(p["head"]["last_error"], "2xx but undelivered: spawn_failed", "{v}");
    assert_eq!(v["give_way"], json!({ "refusals": GIVE_WAY_REFUSALS, "after_secs": GIVE_WAY_AFTER_SECS }), "{v}");

    // The first refusal an hour and more ago: the next refusal gives way.
    let mut t = outbox_tries::read(&head_path).unwrap();
    t.first_refused_at = Some(chrono::Utc::now() - chrono::Duration::seconds(GIVE_WAY_AFTER_SECS + 60));
    std::fs::write(outbox_tries::path_for(&head_path), serde_json::to_vec(&t).unwrap()).unwrap();
    let outcome = drain_peer_with(&fp, |_, b| answer(b));
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 1, dead_lettered: 1 });
    assert!(queued_ids(&fp).is_empty());
    let dead = outbox::list_dead_for_peer(&fp);
    assert_eq!(dead.len(), 1);
    assert_eq!(dead[0].msg_uuid, head);
    assert!(dead[0].reason.starts_with("gave up: the other server refused it 8 times over 61 min (last: 2xx but undelivered: spawn_failed)"), "{}", dead[0].reason);
    assert_eq!(outbox_tries::read(&head_path), None, "its tries leave with it");
    let n = notes(&ws_path);
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(n[0].contains("Why: gave up: the other server refused it 8 times"), "{}", n[0]);
}

/// The rule's arithmetic: both the count and the hour.
#[test]
fn gives_way_needs_both_the_count_and_the_hour() {
    let now = chrono::Utc::now();
    let t = |refusals: u32, mins: i64| outbox_tries::Tries {
        tries: refusals,
        refusals,
        first_refused_at: Some(now - chrono::Duration::minutes(mins)),
        last_try_at: now,
        last_error: String::new(),
    };
    assert!(!gives_way(&t(GIVE_WAY_REFUSALS - 1, 600), now), "too few");
    assert!(!gives_way(&t(50, 59), now), "too soon");
    assert!(gives_way(&t(GIVE_WAY_REFUSALS, 60), now));
    let none = outbox_tries::Tries { first_refused_at: None, ..t(50, 0) };
    assert!(!gives_way(&none, now), "no refusal yet");
    for code in ["workspace_not_found", "no_agent_mode", "main_chat_missing", "folder_trust_denied", "shell_tab_needs_admin"] {
        assert!(live_reason_is_permanent(code), "{code}");
    }
    for code in ["spawn_failed", "pty_died", "pty_stalled", "hitl_gate_open", "dormant_no_wake", "not_recorded", "something_new"] {
        assert!(!live_reason_is_permanent(code), "{code}");
    }
    for s in [408, 425, 429] {
        assert!(status_may_pass(s), "{s}");
    }
    for s in [400, 401, 403, 404, 409, 410, 422] {
        assert!(!status_may_pass(s), "{s}");
    }
}

/// A peer that doesn't answer (or answers 5xx) holds its whole queue:
/// never counted against the head, however many tries; the last error
/// shows.
#[test]
fn a_peer_that_is_down_never_makes_the_head_give_way() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
    let (ws, _) = sender_ws("down");
    let fp = pin_trusted();
    queue(&fp, &ws, "bob", "one", 120);
    queue(&fp, &ws, "bob", "two", 60);
    for n in 0..12 {
        let outcome = drain_peer_with(&fp, |_, _| if n % 2 == 0 { Err("POST: connection refused".into()) } else { Ok((502, "bad gateway".into())) });
        assert_eq!(outcome, DrainOutcome::Stalled { delivered: 0, dead_lettered: 0, remaining: 2 });
    }
    let head = &outbox::list_for_peer_ordered(&fp)[0];
    let mut t = outbox_tries::read(&head.path).expect("tries");
    assert_eq!((t.tries, t.refusals, t.first_refused_at), (12, 0, None));
    assert_eq!(t.last_error, "HTTP 502: bad gateway");
    t.last_try_at = chrono::Utc::now() - chrono::Duration::days(2);
    assert!(!gives_way(&t, chrono::Utc::now()));
    assert!(outbox::list_dead_for_peer(&fp).is_empty());
}

// ── drop ──

fn passport() -> String {
    crate::session_token::mint_session_token(
        &k2_core::session::SessionId::new(),
        "pane-fed-outbox",
        crate::session_token::HookPrincipal { workspace_uuid: "w-fed-outbox".into(), agent_address: "fed-outbox-agent".into() },
        crate::session_token::CredMode::ApiKey,
        crate::session_token::Provider::Anthropic,
    )
}

fn answer(r: &CliResponse) -> (String, Value) {
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

/// The owner drops the stuck head: it is dead-lettered as dropped (kept,
/// not sent), its sender is told, the drop is audited, and the next drain
/// delivers the rest. A GET is 405; an agent's passport is owner_only and
/// drops nothing; no credential, 403.
#[test]
fn the_owner_drops_the_head_and_the_rest_go() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
    let (ws, ws_path) = sender_ws("drop");
    let fp = pin_trusted();
    let stuck = queue(&fp, &ws, "bob", "stuck", 120);
    let owner = "owner-tok-fed-outbox";
    let q = format!("token={owner}");
    let body = json!({ "id": stuck[..8] }).to_string();

    let (s, v) = answer(&drop_route(&q, owner, false, body.as_bytes()));
    assert_eq!(s, "405 Method Not Allowed", "{v}");
    let (s, v) = answer(&drop_route(&format!("token={}", passport()), owner, true, body.as_bytes()));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!("owner_only")), "{v}");
    let (s, _) = answer(&drop_route("token=nope", owner, true, body.as_bytes()));
    assert_eq!(s, "403 Forbidden");
    let (s, _) = answer(&drop_route("", owner, true, body.as_bytes()));
    assert_eq!(s, "403 Forbidden");
    assert_eq!(queued_ids(&fp), vec![stuck.clone()], "nothing dropped yet");

    // While a delivery of that peer runs, the drop waits its turn.
    let busy = with_peer_claim(&fp, || answer(&drop_route(&q, owner, true, body.as_bytes()))).expect("claim");
    assert_eq!((busy.0.as_str(), &busy.1["error"]["code"]), ("409 Conflict", &json!("busy")), "{}", busy.1);

    let (s, v) = answer(&drop_route(&q, owner, true, body.as_bytes()));
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((&v["dropped"], &v["to"], &v["queued"]), (&json!(stuck), &json!("bob"), &json!(0)), "{v}");
    assert!(queued_ids(&fp).is_empty());
    let dead = outbox::list_dead_for_peer(&fp);
    assert_eq!((dead.len(), dead[0].reason.as_str()), (1, "dropped by owner-token"));
    let lines: Vec<Value> = k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .filter(|e| e["event"] == DROP_AUDIT && e["outcome"].as_str().unwrap_or("").contains(&stuck))
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["user"], "owner-token", "{lines:?}");
    let n = notes(&ws_path);
    assert_eq!(n.len(), 1, "{n:?}");
    assert!(n[0].contains("Why: dropped by owner-token") && n[0].contains("took it out of the queue"), "{}", n[0]);

    // Gone: not found again; a bad or short id, or none, says so.
    let (s, v) = answer(&drop_route(&q, owner, true, body.as_bytes()));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("404 Not Found", &json!("not_found")), "{v}");
    let (s, v) = answer(&drop_route(&q, owner, true, br#"{"id":"abc"}"#));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_id")), "{v}");
    let (s, v) = answer(&drop_route(&q, owner, true, b"{}"));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("id_required")), "{v}");

    // With the head gone, the next one is the head and delivers.
    let next = queue(&fp, &ws, "carol", "next", 30);
    let outcome = drain_peer_with(&fp, |_, _| Ok((200, DELIVERED.to_string())));
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 1, dead_lettered: 0 });
    assert!(!queued_ids(&fp).contains(&next));
}

/// An Admin login drops too (the route's floor); a Member doesn't.
#[test]
fn an_admin_drops_and_a_member_does_not() {
    use k2_core::connect_users::{self as cu, Role};
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
    let (ws, _) = sender_ws("adm");
    let fp = pin_trusted();
    let a = queue(&fp, &ws, "bob", "a", 120);
    let session = |role: Role| {
        let user = format!("fo{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        cu::add_user(&user, "password123").expect("add_user");
        if role != Role::Member {
            cu::set_role(&user, role).expect("set_role");
        }
        let epoch = cu::live_user_epoch(&user).expect("live");
        (user.clone(), cu::create_device_session(&user, epoch, "d1", "Test", "owner-token", true).expect("session"))
    };
    let (_, member) = session(Role::Member);
    let (admin_user, admin) = session(Role::Admin);
    let body = json!({ "id": a }).to_string();
    let (s, _) = answer(&drop_route(&format!("token={member}"), "owner-x", true, body.as_bytes()));
    assert_eq!(s, "403 Forbidden");
    let (s, v) = answer(&drop_route(&format!("token={admin}"), "owner-x", true, body.as_bytes()));
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(outbox::list_dead_for_peer(&fp)[0].reason, format!("dropped by user:{admin_user}"));
}

/// A direct send whose live delivery failed there says its own reason and
/// what it means, never "declined_by_peer".
#[test]
fn a_live_failure_on_a_direct_send_says_its_own_reason() {
    let h = live_failure_hint("sam::far.k2.dev", "workspace_not_found");
    assert!(
        h.starts_with("'sam::far.k2.dev' did not take the message: workspace_not_found. The other server found no single agent by that name"),
        "{h}"
    );
    assert!(h.contains("differ only by case") && !h.contains("may pass"), "{h}");
    assert_eq!(
        live_failure_hint("bob::far", "spawn_failed"),
        "'bob::far' did not take the message: spawn_failed. It may pass: send it again in a while."
    );
}

/// The owner's own undelivered sends (no sending workspace) get one Tickets
/// notice for the Owners and Admins per drain pass, through the daemon's
/// owner-notice path; an agent's send gets its inbox note, never a notice.
#[test]
fn the_owner_s_own_undelivered_sends_get_one_notice_per_pass() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _base = k2_core::test_env::EnvVar::set("K2_FEDERATION_INBOUND_BASE", "http://127.0.0.1:9");
    let (ws, ws_path) = sender_ws("own");
    let fp = pin_trusted();
    let a = queue(&fp, "peer:local", "ghost", "owner one", 300);
    let b = queue(&fp, "peer:local", "ghost", "owner two", 200);
    queue(&fp, &ws, "ghost", "from the agent", 100);
    let outcome = drain_peer_with(&fp, |_, _| Ok((200, live_failure("workspace_not_found"))));
    assert_eq!(outcome, DrainOutcome::Drained { delivered: 0, dead_lettered: 3 });

    let notices: Vec<(String, String, String)> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = conn.prepare("SELECT project_id, title, body FROM feedback WHERE agent_name = ?1").expect("prepare");
        st.query_map([OWNER_NOTICE_FROM], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))
            .expect("query")
            .map(|x| x.expect("row"))
            .collect()
    };
    assert_eq!(notices.len(), 1, "one notice for the pass: {notices:?}");
    let (project, title, body) = &notices[0];
    assert_eq!(project, k2_core::db::AUDIT_SENTINEL_IDS[0]);
    assert!(title.starts_with("Not delivered: 2 messages from this server's owner to"), "{title}");
    assert!(body.contains(&format!("Id: {a}")) && body.contains(&format!("Id: {b}")), "{body}");
    assert!(!body.contains("from the agent"), "the agent's send is not in the owner's notice: {body}");
    assert_eq!(notes(&ws_path).len(), 1, "the agent's own send is its inbox note");
}
