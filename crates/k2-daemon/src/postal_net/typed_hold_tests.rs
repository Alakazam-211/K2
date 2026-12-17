//! A Postal message typed at a prompt (its text went into the agent's
//! input box, then a prompt opened before its Enter) is never lost and
//! never typed again: its stored file stays its text until the Enter (the
//! landing ends, no inbox item), a give-up (the inbox, once) or a restart
//! (the inbox, once, saying it may already be typed in the terminal).
//!
//! Each test runs the real landing against a fake agent CLI in a live
//! terminal (`held_messages_tests::rig`), on the agent's delivery lane.

use std::path::Path;
use std::time::{Duration, Instant};

use k2_core::postal::files::{self, Inbound};
use k2_core::postal::route::{Plan, Target};
use serde_json::Value;

use super::receive::tests::{setup, Box1};
use super::receive::{land_now, land_waiting};
use crate::held_messages::testing;
use crate::held_messages_tests::rig::{Event, Rig};

const FROM: &str = "alice::bravo.postal.bot";
const TEXT: &str = "TYPED-HOLD-BODY-7f3a please rebase";
/// K2's words in the inbox item a restart writes (`msg_hold::MAY_ALREADY_BE_TYPED`).
const MAY_BE_TYPED: &str = "may already be typed into the agent's terminal";

fn db<T>(f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
    let shared = k2_core::db::shared();
    let conn = shared.lock();
    f(&conn)
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The receiving workspace's agent: a fake Claude in a live terminal, its
/// workspace's active terminal.
fn agent(b: &Box1) -> Rig {
    let project_id: String = db(|c| c.query_row("SELECT id FROM projects WHERE path = ?1", [b.ws_path.to_string_lossy().into_owned()], |r| r.get(0)).expect("the project"));
    let rig = Rig::start_in("claude", &format!("postal-held-{}", uuid::Uuid::new_v4().simple()), Some(b.ws_path.clone()));
    db(|c| {
        k2_core::db::schema::WorkspaceSession::upsert(c, &format!("ws-{project_id}"), &project_id, None, None, "claude", "system", "running").expect("its chat");
        c.execute("UPDATE workspace_sessions SET active_terminal_id = ?1 WHERE project_id = ?2", rusqlite::params![rig.id(), project_id]).expect("its terminal");
    });
    rig
}

/// A received message planned for the terminal: its delivery row and its
/// stored file, as `receive::deliver` leaves them.
fn received(b: &Box1) -> String {
    let id = k2_core::hire::deliveries::new_id();
    let plan = Plan { targets: vec![Target::Terminal], wake: false, adjusted: vec![] };
    let workspace_id = db(|c| {
        let ws = k2_core::postal::store::handle(c, &b.handle_id).expect("the handle").workspace_id;
        let row = k2_core::hire::deliveries::Delivery {
            id: id.clone(),
            via: "postal".into(),
            target_workspace_id: Some(ws.clone()),
            target: b.ws_path.to_string_lossy().into_owned(),
            postal_msg_id: Some(k2_core::postal::new_id()),
            sender_address: Some(FROM.into()),
            landed: Some(serde_json::json!({ "plan": plan, "done": [] }).to_string()),
            ..Default::default()
        };
        k2_core::hire::deliveries::record(c, &row).expect("the row");
        ws
    });
    let i = Inbound {
        delivery_id: id.clone(),
        message_id: k2_core::postal::new_id(),
        workspace_id,
        to: b.scout_addr.clone(),
        from: FROM.into(),
        badge: "p_0123456789abcdef0123".into(),
        content_type: "text/plain; charset=utf-8".into(),
        body_b64: Inbound::encode_body(TEXT.as_bytes()),
        files: vec![],
        held: false,
        plan,
        tries: 0,
        next_at: 0,
    };
    files::save_inbound(&i).expect("the stored file");
    id
}

fn row(id: &str) -> k2_core::hire::deliveries::Delivery {
    db(|c| k2_core::hire::deliveries::get(c, id)).expect("the row")
}

fn landing(id: &str) -> Value {
    row(id).landed.as_deref().and_then(|l| serde_json::from_str(l).ok()).unwrap_or(Value::Null)
}

fn stored(id: &str) -> Option<Inbound> {
    files::inbound().into_iter().find(|i| i.delivery_id == id)
}

/// The Postal inbox items in the workspace, and every word written there.
fn inbox(ws: &Path) -> (usize, String) {
    let n = k2_core::inbox::search(ws, &format!("Postal from {FROM}")).len();
    let mut words = String::new();
    let mut stack = vec![ws.join(".k2")];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(s) = std::fs::read_to_string(&p) {
                words.push_str(&s);
            }
        }
    }
    (n, words)
}

/// What the agent submitted that carries the message.
fn submitted(rig: &Rig) -> Vec<String> {
    rig.received().into_iter().filter(|t| t.contains(TEXT)).collect()
}

/// Its text in the input box, a prompt open, its Enter held: the landing
/// says so and the stored file stays. Returns the message's id.
fn typed_at_a_prompt(b: &Box1, rig: &mut Rig) -> String {
    rig.scene("trap");
    let id = received(b);
    land_now(&id);
    let seen = |rig: &Rig| format!("landing {}; row {:?}; inbox items {}; events {:?}; screen:\n{}", landing(&id), row(&id).state, inbox(&b.ws_path).0, rig.events(), rig.screen());
    // The case itself: its text went in, a prompt opened, its Enter waits.
    assert_eq!(testing::count(&rig.id()), 1, "its Enter waits for the prompt: {}", seen(&*rig));
    assert!(stored(&id).is_some(), "its stored file is its text while its Enter is held: {}", seen(&*rig));
    let l = landing(&id);
    assert_eq!(l["typedHeld"].as_bool(), Some(true), "the landing says the terminal holds it typed: {l}");
    assert!(l["terminalStarted"].as_bool() == Some(true) && !l["done"].as_array().is_some_and(|d| d.iter().any(|t| t == "terminal")), "{l}");
    assert!(!row(&id).delivered, "not landed yet");
    assert_eq!(inbox(&b.ws_path).0, 0, "no inbox item while its Enter is held");
    assert!(submitted(rig).is_empty(), "nothing sent while the prompt is open");
    // Looks at the stored file meanwhile leave it as it is.
    land_now(&id);
    let again = stored(&id).expect("still kept");
    assert!(again.next_at > super::pairing::now(), "looked at again later");
    assert_eq!(inbox(&b.ws_path).0, 0, "still no inbox item");
    id
}

/// (b) The prompt is answered: its Enter goes in once, the landing ends,
/// the file goes, and there is no inbox item.
#[test]
fn a_typed_postal_message_whose_enter_goes_in_lands_once_and_its_file_goes() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    rig.scene("idle");
    wait_for("the stored file goes", || stored(&id).is_none());
    wait_for("its Enter", || !submitted(&rig).is_empty());
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(submitted(&rig).len(), 1, "typed in once: {:?}", rig.events());
    let (d, l) = (row(&id), landing(&id));
    assert!(d.delivered, "the landing is final: {d:?}");
    assert_eq!(l["typedHeld"].as_bool(), Some(false), "{l}");
    assert!(l["done"].as_array().is_some_and(|d| d.iter().any(|t| t == "terminal")), "{l}");
    assert_eq!(inbox(&b.ws_path).0, 0, "no inbox item");
    land_waiting();
    assert_eq!((submitted(&rig).len(), inbox(&b.ws_path).0), (1, 0), "nothing more");
}

/// (a) A restart while its Enter is held: the hold is gone with the
/// daemon. The next landing puts it in the inbox once, with K2's words that
/// it may already be typed, removes the file, and types nothing, even
/// once the prompt is answered.
#[test]
fn a_typed_postal_message_a_restart_finds_goes_to_the_inbox_once_and_is_never_typed() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    let events = rig.events();

    // The daemon stops: what it held in memory is gone. Its next start
    // lands what waits (`land_waiting`, the file's time come).
    testing::stop(&rig.id());
    let mut f = stored(&id).expect("the file survives the restart");
    f.next_at = 0;
    files::save_inbound(&f).expect("its time has come");
    land_waiting();

    assert!(stored(&id).is_none(), "the file is gone");
    let (n, words) = inbox(&b.ws_path);
    assert_eq!(n, 1, "exactly one inbox item");
    assert!(words.contains(MAY_BE_TYPED) && words.contains(TEXT), "the item says it may already be typed, with the text: {words}");
    assert!(row(&id).delivered, "landed");
    assert_eq!(landing(&id)["typedHeld"].as_bool(), Some(false));
    land_waiting();
    land_now(&id);
    assert_eq!(inbox(&b.ws_path).0, 1, "still one");
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.events(), events, "nothing typed after the restart, not even an Enter");
    assert!(submitted(&rig).is_empty());
}

/// (c) Given up (24 hours, or its session ended): the inbox, once, from the
/// stored file, which goes. Nothing is typed.
#[test]
fn a_typed_postal_message_given_up_goes_to_the_inbox_once() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    let events = rig.events();
    testing::age(&rig.id(), k2_core::msg_hold::HELD_MAX_AGE_MS);
    wait_for("the stored file goes", || stored(&id).is_none());
    let (n, words) = inbox(&b.ws_path);
    assert_eq!(n, 1, "exactly one inbox item");
    assert!(words.contains(TEXT), "{words}");
    assert!(row(&id).delivered, "landed");
    assert_eq!(testing::count(&rig.id()), 0, "nothing waits");
    land_waiting();
    assert_eq!(inbox(&b.ws_path).0, 1, "still one");
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.events(), events, "nothing typed");
}

/// A crash between the restart's steps (inbox item, final landing, file
/// removed) lands it once: after the item, the next start finds the item
/// already written; after the final landing, it only removes the file.
#[test]
fn a_crash_between_the_restarts_steps_lands_it_once() {
    let b = setup();
    let mut rig = agent(&b);
    let id = typed_at_a_prompt(&b, &mut rig);
    testing::stop(&rig.id());
    let mut f = stored(&id).expect("the file");
    f.next_at = 0;
    files::save_inbound(&f).expect("its time has come");
    land_waiting();
    assert_eq!(inbox(&b.ws_path).0, 1);
    let done = landing(&id);
    assert!(done["inboxId"].is_string(), "the item is kept on the landing: {done}");

    // Cut off after the inbox item: the landing has its id, the row isn't
    // final, the file is there.
    let mut cut = done.clone();
    cut["typedHeld"] = Value::Bool(true);
    cut["done"] = serde_json::json!([]);
    db(|c| k2_core::postal::seen::set_landed(c, &id, &cut.to_string(), false)).expect("as the crash left it");
    files::save_inbound(&f).expect("the file");
    land_waiting();
    assert!(stored(&id).is_none() && row(&id).delivered, "settled");
    assert_eq!(inbox(&b.ws_path).0, 1, "no second item");

    // Cut off after the final landing: only the file is left.
    files::save_inbound(&f).expect("the file");
    land_waiting();
    assert!(stored(&id).is_none(), "the file goes");
    assert_eq!(inbox(&b.ws_path).0, 1, "no second item");
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2000));
    assert!(submitted(&rig).is_empty(), "never typed: {:?}", rig.events());
    assert!(!rig.events().contains(&Event::Answered));
}
