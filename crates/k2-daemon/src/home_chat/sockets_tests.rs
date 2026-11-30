//! Home chat events socket health (0.46.20): a socket whose pings go
//! unanswered is dropped and its login's slot freed; a socket that answers
//! stays; the per-login live count is an Owner/Admin read. Each test fails
//! loudly.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

use super::events_ws::{self, End, PongWatch, MAX_PER_LOGIN, MISSED_PONGS_DROP};
use super::tests::{deps_with, FakeApi, SERIAL};
use super::{follower, people, routes, set_deps};
use crate::compute_routes::Who;
use k2_core::connect_users::Role;
use k2_core::tool_hook::features::HomeChatFeatures;

const OWNER: &str = "owner-token-for-the-socket-health-tests";
const PING: Duration = Duration::from_millis(150);

type ClientWs = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

#[test]
fn two_unanswered_pings_in_a_row_drop_the_socket() {
    assert_eq!(MISSED_PONGS_DROP, 2);
    let mut w = PongWatch::default();
    assert!(!w.ping_due(), "the first ping is sent");
    assert!(!w.ping_due(), "one unanswered ping: the second is sent");
    assert_eq!(w.missed(), 1);
    assert!(w.ping_due(), "the second went unanswered too: dropped");
    assert_eq!(w.missed(), 2);

    // An answer between pings resets the count, however long it runs.
    let mut w = PongWatch::default();
    for i in 0..10 {
        assert!(!w.ping_due(), "ping {i}");
        w.heard();
    }
    assert_eq!(w.missed(), 0);
    // One miss, then an answer: back to none.
    assert!(!w.ping_due());
    assert!(!w.ping_due());
    w.heard();
    assert!(!w.ping_due());
    assert!(!w.ping_due(), "one miss after the reset is not a drop");
}

/// A login's session and its Home chat caller.
fn login(name: &str) -> (String, people::Caller) {
    k2_core::connect_users::add_user(name, "a-long-password-3").expect("add_user");
    k2_core::connect_users::set_role(name, Role::Member).expect("set_role");
    let tok = k2_core::connect_users::create_session(name);
    let c = people::caller(&format!("token={tok}"), None, OWNER).unwrap_or_else(|r| panic!("caller refused: {} {}", r.code, r.hint));
    (tok, c)
}

/// The real events handler on a loopback port with a short ping interval,
/// holding `slot` as the dispatcher does (freed when the handler returns).
async fn open(ext: &str, token: &str, slot: events_ws::Slot) -> (ClientWs, tokio::task::JoinHandle<End>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let (ext, token) = (ext.to_string(), token.to_string());
    let server = tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let end = events_ws::serve_every(&mut s, ext, token, OWNER.to_string(), PING).await;
        drop(slot);
        end
    });
    let (ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}{}", routes::EVENTS)).await.expect("the socket opens");
    (ws, server)
}

/// The hello frame (read before a client goes quiet).
async fn hello(ws: &mut ClientWs) {
    match tokio::time::timeout(Duration::from_secs(10), ws.next()).await {
        Ok(Some(Ok(Message::Text(t)))) => {
            let v: Value = serde_json::from_str(&t).expect("json");
            assert_eq!(v["type"], "hello", "{v}");
        }
        other => panic!("no hello: {other:?}"),
    }
}

/// The bug (K2 Companion, 0.46.19): a suspended phone's socket never
/// answered a ping and never errored, so it held its slot and the next
/// socket got 429 `too_many_sockets`. Now: at the cap a fourth is refused;
/// the quiet socket is dropped after two unanswered pings (`MissedPongs`),
/// its slot comes free and a new socket fits; a socket that keeps reading
/// (and so answers every ping) stays open the whole time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
// The serial lock spans the whole test on purpose: the deps seam and the
// held people are process-wide (as in `tests.rs`).
#[allow(clippy::await_holding_lock)]
async fn a_socket_that_never_answers_is_dropped_and_frees_its_slot() {
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let _home = k2_core::test_env::TempHome::new();
    let api = Arc::new(FakeApi::default());
    set_deps(Some(deps_with(api, "127.0.0.1:9".into(), HomeChatFeatures::default())));
    let (tok, c) = login("hcpong");
    assert_eq!(events_ws::live_count(&c.login), 0);

    // Two live sockets (they keep reading) and one quiet one: the cap.
    let (mut alive, alive_srv) = open(&c.ext, &tok, events_ws::take_slot(&c.login).expect("slot 1")).await;
    let (mut quiet, quiet_srv) = open(&c.ext, &tok, events_ws::take_slot(&c.login).expect("slot 2")).await;
    let third = events_ws::take_slot(&c.login).expect("slot 3");
    assert_eq!(events_ws::live_count(&c.login), MAX_PER_LOGIN);
    assert!(events_ws::take_slot(&c.login).is_none(), "a fourth is refused at the cap");
    hello(&mut alive).await;
    hello(&mut quiet).await;

    // The live client reads (tungstenite answers each ping as it reads);
    // the quiet one never reads again, so its pings go unanswered.
    let reader = tokio::spawn(async move {
        let mut pings = 0u32;
        let deadline = tokio::time::Instant::now() + PING * 8;
        loop {
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(left, alive.next()).await {
                Err(_) => return (alive, pings),
                Ok(Some(Ok(Message::Ping(_)))) => pings += 1,
                Ok(Some(Ok(_))) => {}
                Ok(other) => panic!("the answering socket ended: {other:?}"),
            }
        }
    });

    let end = tokio::time::timeout(PING * 6, quiet_srv).await.expect("the quiet socket was dropped in time").expect("join");
    assert_eq!(end, End::MissedPongs);
    assert_eq!(events_ws::live_count(&c.login), MAX_PER_LOGIN - 1, "its slot came free");
    let fourth = events_ws::take_slot(&c.login).expect("a new socket fits after the drop");

    let (alive, pings) = reader.await.expect("reader");
    assert!(pings >= 4, "the answering socket was pinged {pings} times over 8 intervals");
    assert!(!alive_srv.is_finished(), "the answering socket is still open");

    drop((alive, quiet, third, fourth));
    let end = tokio::time::timeout(Duration::from_secs(5), alive_srv).await.expect("the answering socket's handler ends").expect("join");
    assert_eq!(end, End::Closed);
    assert_eq!(events_ws::live_count(&c.login), 0);
    follower::release_all();
    set_deps(None);
}

/// `GET /cli/home-chat/sockets`: the owner token, an Owner or an Admin
/// reads every login's live count; a Member, a Voice & Chat only login and
/// an agent get 403, no credential 401, a POST 405.
#[test]
fn the_sockets_read_is_owner_and_admin_only() {
    let a = events_ws::take_slot("hcread-a").expect("a1");
    let b = events_ws::take_slot("hcread-a").expect("a2");
    let c = events_ws::take_slot("hcread-b").expect("b1");
    let login = |role| Who::Login { username: "someone".into(), role };
    for who in [Who::Owner, login(Role::Owner), login(Role::Admin)] {
        let r = routes::sockets_route(&who, false);
        assert!(r.status.starts_with("200"), "{who:?}: {} {}", r.status, r.body);
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["maxPerLogin"], MAX_PER_LOGIN, "{v}");
        assert_eq!(v["missedPongsDrop"], MISSED_PONGS_DROP, "{v}");
        let rows: HashMap<String, u64> = v["logins"]
            .as_array()
            .expect("logins")
            .iter()
            .map(|r| (r["login"].as_str().expect("login").to_string(), r["sockets"].as_u64().expect("sockets")))
            .collect();
        assert_eq!(rows.get("hcread-a"), Some(&2), "{v}");
        assert_eq!(rows.get("hcread-b"), Some(&1), "{v}");
        assert!(v["total"].as_u64().expect("total") >= 3, "{v}");
    }
    let agent = Who::Agent { project_id: "p".into(), session_id: "s".into() };
    for who in [login(Role::Member), login(Role::VoiceChat), agent, Who::Wrong] {
        let r = routes::sockets_route(&who, false);
        assert!(r.status.starts_with("403"), "{who:?}: {} {}", r.status, r.body);
        assert!(!r.body.contains("hcread-a"), "{who:?} saw the counts: {}", r.body);
    }
    let r = routes::sockets_route(&Who::Invalid, false);
    assert!(r.status.starts_with("401"), "{}", r.status);
    let r = routes::sockets_route(&Who::Owner, true);
    assert!(r.status.starts_with("405"), "{}", r.status);
    drop((a, b, c));
    assert_eq!(events_ws::live_count("hcread-a"), 0);
}

/// The route policy holds the read at the Admin floor: a Member's token is
/// refused before the handler, an Admin's passes, and the row is not on
/// the Voice & Chat only allowlist.
#[test]
fn the_sockets_read_takes_the_admin_floor() {
    use crate::routes::route_policy::{lookup, role_gate, VOICE_CHAT_ALLOWLIST};
    let _g = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let _home = k2_core::test_env::TempHome::new();
    assert!(routes::is_route(routes::SOCKETS));
    assert!(lookup(routes::SOCKETS).is_some(), "a policy row");
    assert!(!VOICE_CHAT_ALLOWLIST.contains(&("GET", routes::SOCKETS)));
    let token = |name: &str, role| {
        k2_core::connect_users::add_user(name, "a-long-password-3").expect("add_user");
        k2_core::connect_users::set_role(name, role).expect("set_role");
        format!("token={}", k2_core::connect_users::create_session(name))
    };
    let member = token("hcmember", Role::Member);
    let r = role_gate("GET", routes::SOCKETS, &member, OWNER).expect("a Member is refused");
    assert!(r.status.starts_with("403"), "{} {}", r.status, r.body);
    let admin = token("hcadmin", Role::Admin);
    if let Some(r) = role_gate("GET", routes::SOCKETS, &admin, OWNER) {
        panic!("an Admin is refused: {} {}", r.status, r.body);
    }
}
