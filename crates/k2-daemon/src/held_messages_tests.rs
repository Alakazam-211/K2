//! A message never answers an open prompt: with a
//! permission prompt or a question on the agent's screen nothing at all is
//! typed, and the message goes in once, in order, when it is answered.

pub(crate) mod rig;

use std::time::Duration;

use rig::{Event, Rig};

use std::time::Instant;

use k2_core::delivery_journal as journal;
use k2_core::hire::deliveries::{self, Delivery};
use k2_core::msg_hold;

use crate::held_messages::{self, testing};
use crate::workspace_msg::{self, deliver_live, DEFAULT_WAKE_TIMEOUT};

/// A `k2 msg` to the rig's session, as its JSON answer.
fn send(rig: &Rig, text: &str) -> serde_json::Value {
    let r = deliver_live(&rig.id(), text, "sales", "", false, DEFAULT_WAKE_TIMEOUT);
    serde_json::to_value(&r).expect("answer")
}

fn assert_held(answer: &serde_json::Value) {
    assert_eq!(
        (answer["success"].as_bool(), answer["state"].as_str()),
        (Some(true), Some("held_at_prompt")),
        "held, and the sender is told so: {answer}"
    );
}

/// Nothing reached the terminal: no text, no Enter, not even a space
/// (Claude's prompt denies by itself after two minutes, and any key stops
/// that countdown).
fn assert_untouched(rig: &Rig, why: &str) {
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(rig.events(), Vec::new(), "{why}: nothing may be typed; the screen:\n{}", rig.screen());
}

/// One scene: the message waits while `scene` is open and goes in once
/// when it is answered.
fn holds_then_delivers_once(kind: &str, scene: &str) {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start(kind);
    rig.scene(scene);
    let answer = send(&rig, "please rebase your branch");
    assert_untouched(&rig, "a prompt is open");
    assert_held(&answer);
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from sales] please rebase your branch".to_string()], "delivered once, after the answer");
    assert!(!rig.events().contains(&Event::Answered), "no Enter of ours answered a prompt");
}

#[test]
fn claudes_rm_prompt_is_never_answered_by_a_message() {
    holds_then_delivers_once("claude", "rm");
}

#[test]
fn claudes_question_menu_is_never_answered_by_a_message() {
    holds_then_delivers_once("claude", "question");
}

#[test]
fn codexs_approval_prompt_is_never_answered_by_a_message() {
    holds_then_delivers_once("codex", "rm");
}

#[test]
fn two_held_messages_keep_their_order() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let answers = [send(&rig, "first"), send(&rig, "second")];
    assert_untouched(&rig, "a prompt is open");
    answers.iter().for_each(assert_held);
    rig.scene("idle");
    assert_eq!(rig.wait_received(2), vec!["[from sales] first".to_string(), "[from sales] second".to_string()]);
}

/// The prompt opens after the text went into the input box and before its
/// Enter: no Enter is sent, and the message still arrives once.
#[test]
fn a_prompt_that_opens_before_enter_is_not_answered() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let answer = send(&rig, "run the tests please");
    assert_untouched(&rig, "the prompt opened before Enter");
    assert_held(&answer);
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from sales] run the tests please".to_string()]);
}

/// A transcript that quotes a prompt, above an idle input box, holds
/// nothing.
#[test]
fn a_quoted_prompt_in_the_transcript_does_not_hold() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("quoted");
    let answer = send(&rig, "good morning");
    assert_eq!((answer["success"].as_bool(), answer.get("state")), (Some(true), None), "{answer}");
    assert_eq!(rig.wait_received(1), vec!["[from sales] good morning".to_string()]);
}

/// A person's own keystrokes are never held: what they type at the prompt
/// reaches it.
#[test]
fn a_person_typing_at_the_prompt_is_not_held() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    rig.live.write(b"\r").expect("the person's Enter");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !rig.events().contains(&Event::Answered) {
        assert!(std::time::Instant::now() < deadline, "the person's Enter never arrived: {:?}", rig.events());
        std::thread::sleep(Duration::from_millis(20));
    }
}

// ── Kept, and where it ends ──────────────────────────────────────────

/// A registered workspace in a temp folder, and a rig whose agent runs in
/// it.
fn workspace_rig(kind: &str) -> (Rig, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("k2-held-ws-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("workspace folder");
    let path = dir.to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("held-{id}"), path]).expect("project");
    }
    let rig = Rig::start_in(kind, &format!("held-{id}"), Some(dir.clone()));
    (rig, dir)
}

/// A recorded send (`k2 msg`) to the rig: its answer and its row's id.
fn send_recorded(rig: &Rig, text: &str) -> (serde_json::Value, String) {
    let sender = crate::hire_routes::Sender { workspace_id: None, via: "owner", actor: "owner-token".into(), on_behalf_of: None };
    let (r, id) = crate::hire_routes::deliver_recorded(&rig.id(), text, "sales", "", false, DEFAULT_WAKE_TIMEOUT, "msg", &sender);
    (serde_json::to_value(&r).expect("answer"), id.expect("recorded"))
}

fn row(id: &str) -> Delivery {
    let db = k2_core::db::shared();
    let conn = db.lock();
    deliveries::get(&conn, id).expect("delivery row")
}

fn kept(id: &str) -> Option<journal::JournalRow> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    journal::get(&conn, id).expect("journal")
}

fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !ok() {
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// What a stopped daemon leaves, and its next boot.
fn restart(rig: &Rig) -> usize {
    testing::stop(&rig.id());
    let db = k2_core::db::shared();
    let rows = {
        let conn = db.lock();
        journal::pending(&conn).expect("pending")
    };
    held_messages::restore(&db, rows)
}

/// The row says held and why while it waits, and typed in afterwards; its
/// text is kept exactly that long.
#[test]
fn a_held_messages_row_says_held_then_delivered() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (answer, id) = send_recorded(&rig, "please rebase");
    assert_held(&answer);
    let r = row(&id);
    assert_eq!(
        (r.state.as_deref(), r.delivered, r.reason.as_deref(), r.finished_at_ms, r.target_session_id.as_deref()),
        (Some("held_at_prompt"), false, Some(msg_hold::HELD_AT_PROMPT), None, Some(rig.id().as_str()))
    );
    assert!(kept(&id).is_some_and(|j| j.body.contains("please rebase")), "the whole text is kept");
    rig.scene("idle");
    let got = rig.wait_received(1);
    assert_eq!(got, vec![format!("[from sales · {id}] please rebase")]);
    wait_for("the outcome", || row(&id).delivered);
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.reason.as_deref()), (Some("typed_in"), None));
    assert!(r.finished_at_ms.is_some());
    assert_eq!(kept(&id), None, "the text goes with the outcome");
}

#[test]
fn a_restart_while_held_still_delivers_once_and_in_order() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, _dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, a) = send_recorded(&rig, "first");
    let (_, b) = send_recorded(&rig, "second");
    assert_eq!(restart(&rig), 2, "both wait again");
    assert_untouched(&rig, "still open after the restart");
    rig.scene("idle");
    assert_eq!(rig.wait_received(2), vec![format!("[from sales · {a}] first"), format!("[from sales · {b}] second")]);
    wait_for("both outcomes", || row(&a).delivered && row(&b).delivered);
}

/// After a restart the agent can still be running in k2-ptyd and not be
/// adopted yet. Its held message waits for that: it isn't given up, and it
/// wakes no second session.
#[cfg(unix)]
#[test]
fn a_session_not_adopted_yet_is_waited_for() {
    use k2_core::terminal::ptyd::adopt;
    let _scan = crate::session_liveness::SCAN_TESTS.lock().unwrap_or_else(|e| e.into_inner());
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "still there?");
    // The new daemon: ptyd reports the session, the map doesn't have it.
    testing::stop(&rig.id());
    crate::v2_session_map::forget_for_tests(&rig.key);
    adopt::set_scan_for_tests(adopt::Scan {
        running: vec![k2_ptyd::proto::SessionInfo {
            sid: rig.id(),
            pid: 1,
            state: k2_ptyd::proto::SessionState::Running,
            cols: 100,
            rows: 30,
            ring_start: 0,
            ring_end: 0,
            started_at: 0,
            meta: serde_json::Value::Null,
        }],
        exited: vec![],
        skipped: None,
    });
    assert_eq!(restart(&rig), 1);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(row(&id).state.as_deref(), Some("held_at_prompt"), "it waits for the adoption");
    assert!(k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).is_empty(), "not given up");
    // Adopted, late: the same session, its prompt answered meanwhile.
    crate::v2_session_map::register(rig.key.clone(), rig.live.0.clone());
    adopt::mark_settled(&rig.id());
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec![format!("[from sales · {id}] still there?")]);
    adopt::reset_for_tests();
}

/// A restart in the middle of the typing: it may have arrived, so it is
/// never typed again; the inbox has it and says so.
#[test]
fn a_restart_while_typing_goes_to_the_inbox_not_the_terminal() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "half typed");
    testing::stop(&rig.id());
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(journal::mark_started(&conn, &id, 1).expect("mark"));
    }
    assert_eq!(restart(&rig), 1);
    rig.scene("idle");
    wait_for("the inbox item", || !k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).is_empty());
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    let r = row(&id);
    assert_eq!(r.state.as_deref(), Some("failed"));
    assert!(r.reason.as_deref().is_some_and(|w| w.contains("restarted while it was being typed in")), "{:?}", r.reason);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(rig.received(), Vec::<String>::new(), "never typed");
}

#[test]
fn after_24_hours_it_is_in_the_inbox_and_the_row_says_so() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "nobody answered");
    let marker = format!("delivery-id: {id}");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS - 60_000);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(row(&id).state.as_deref(), Some("held_at_prompt"), "inside its 24 hours");
    testing::age(&rig.id(), 120_000);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    let r = row(&id);
    assert_eq!(
        (r.state.as_deref(), r.delivered, r.reason.as_deref(), deliveries::in_inbox(&r)),
        (Some("failed"), false, Some(msg_hold::Landed::Inbox.reason(msg_hold::HELD_TOO_LONG).as_str()), true)
    );
    let items = k2_core::inbox::search(&dir, &marker);
    assert_eq!(items.len(), 1, "one item: {items:?}");
    assert_eq!(items[0].title, "Message from sales");
    assert!(!k2_core::inbox::search(&dir, "nobody answered").is_empty(), "with its whole text");
    assert_eq!(kept(&id), None);
    rig.scene("idle");
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(rig.received(), Vec::<String>::new(), "the inbox has it: never typed as well");
}

/// A crash between the inbox item and the outcome: the next boot finds its
/// own item by the delivery id and writes the outcome, with no second item.
#[test]
fn a_crash_after_the_inbox_item_leaves_one_item() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "once only");
    let marker = format!("delivery-id: {id}");
    k2_core::inbox::compose(&dir, "Message from sales", &format!("once only\n\n<!-- {marker} -->"), None, Some("msg"), Some("sales")).expect("its item");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 1);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    assert_eq!(k2_core::inbox::search(&dir, &marker).len(), 1);
    assert!(deliveries::in_inbox(&row(&id)));
}

/// No workspace to write in: it reached nowhere, and the row says to send
/// it again.
#[test]
fn with_no_inbox_either_the_row_says_send_it_again() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "to nobody");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 1);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    let r = row(&id);
    assert_eq!(r.reason.as_deref(), Some(msg_hold::Landed::Nowhere.reason(msg_hold::HELD_TOO_LONG).as_str()));
    assert!(!deliveries::in_inbox(&r));
}

/// An inbox that can't be written is tried again: nothing is final, and
/// the text stays, until it can or 24 hours more have passed.
#[test]
fn an_inbox_that_cannot_be_written_is_tried_again_before_anything_is_final() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "the disk is full");
    // The workspace is registered and its folder is away.
    let away = dir.with_extension("away");
    std::fs::rename(&dir, &away).expect("move the folder away");
    testing::age(&rig.id(), msg_hold::HELD_MAX_AGE_MS + 1);
    wait_for("the move to the inbox to begin", || row(&id).reason.as_deref() == Some(msg_hold::MOVING_REASON));
    std::thread::sleep(Duration::from_millis(1200));
    let r = row(&id);
    assert_eq!((r.state.as_deref(), r.finished_at_ms), (Some("held_at_prompt"), None), "nothing is final yet");
    assert!(kept(&id).is_some(), "the text is still kept");
    std::fs::rename(&away, &dir).expect("the folder is back");
    testing::age(&rig.id(), 1);
    wait_for("the outcome", || row(&id).finished_at_ms.is_some());
    assert!(deliveries::in_inbox(&row(&id)));
}

/// The session ended with the prompt open: nothing is typed anywhere, and
/// the message is in the inbox.
#[test]
fn a_session_that_ends_sends_its_messages_to_the_inbox() {
    let _db = k2_core::db::scoped_for_test();
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (_, id) = send_recorded(&rig, "are you there");
    crate::v2_session_map::unregister(&rig.key);
    rig.live.0.kill();
    wait_for("the inbox item", || !k2_core::inbox::search(&dir, &format!("delivery-id: {id}")).is_empty());
}

// ── Every path, and the ones that don't wait ─────────────────────────

/// What fires again and again waits once.
#[test]
fn a_heartbeat_that_fires_all_night_waits_once() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    for _ in 0..4 {
        assert_eq!(workspace_msg::deliver_heartbeat_wake(&rig.live, "Check the queue.", None), Ok(()));
    }
    assert_eq!(testing::count(&rig.id()), 1);
    assert_untouched(&rig, "a prompt is open");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["Check the queue.".to_string()]);
}

/// Notices and signals from the awareness bus take the same road.
#[test]
fn notices_and_signals_wait_too() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    assert!(workspace_msg::inject_notice(&rig.live, "[k2] This chat's address is now sales/reviewer"));
    assert_eq!(workspace_msg::type_signal(&rig.live, "[ops] [status] deployed"), Ok(()));
    let said = workspace_msg::send_message_to_session(&rig.id(), "owner", "the handoff");
    assert!(said.success && said.held(), "{said:?}");
    assert_untouched(&rig, "a prompt is open");
    rig.scene("idle");
    assert_eq!(
        rig.wait_received(3),
        vec!["[k2] This chat's address is now sales/reviewer".to_string(), "[ops] [status] deployed".to_string(), "[from owner] the handoff".to_string()]
    );
}

/// The compose box, a CLI command and an API prompt are refused, as they
/// were for the prompts K2 knew: the person still has their words.
#[test]
fn the_compose_box_is_refused_and_keeps_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let r = workspace_msg::send_message_to_session_with_command(&rig.id(), "owner", "yes do it", "").expect("no command");
    assert_eq!((r.success, r.reason.as_deref(), r.held()), (false, Some("hitl_gate_open"), false));
    assert_eq!(workspace_msg::inject_cli_command(&rig.live.session_id(), "/model opus"), Err("hitl_gate_open"));
    assert!(!workspace_msg::inject_raw_into_session(&rig.live.session_id(), "a prompt", Duration::ZERO));
    let r = held_messages::refusing(|| deliver_live(&rig.id(), "space chat", "chat", "", false, DEFAULT_WAKE_TIMEOUT));
    assert_eq!((r.success, r.reason.as_deref()), (false, Some("hitl_gate_open")));
    assert_untouched(&rig, "a prompt is open");
    assert_eq!(testing::count(&rig.id()), 0, "nothing waits");
}

/// Its text is in the input box when the prompt opens: its Enter follows
/// the answer, for a send that otherwise never waits too.
#[test]
fn a_refused_kind_of_send_still_gets_its_enter_once_its_text_is_in() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("trap");
    let r = workspace_msg::send_message_to_session_with_command(&rig.id(), "owner", "run the tests", "").expect("no command");
    assert!(r.success, "{r:?}");
    assert_untouched(&rig, "the prompt opened before Enter");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from owner] run the tests".to_string()]);
}

/// The activity row alone holds: the agent waits on a person, on a screen
/// K2 can't read as its prompt or its input box.
#[test]
fn a_waiting_row_holds_on_a_screen_nothing_recognises() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("other");
    crate::activity_store::apply(&rig.id(), k2_core::activity::Evidence::LegacyHook("permission"));
    assert_held(&send(&rig, "hello"));
    assert_untouched(&rig, "the row says it waits on a person");
    rig.scene("idle");
    assert_eq!(rig.wait_received(1), vec!["[from sales] hello".to_string()], "the input box wins over a row that missed its end");
}

// ── 0357: the workspace's switch ("Messages wait while the agent asks something") ──
// These run on the process-wide test database: the held queue's own thread
// reads the switch there.

fn set_hold(dir: &std::path::Path, on: bool) {
    let body = serde_json::json!({ "project": dir.to_string_lossy(), "fields": { "hold_messages_at_prompt": if on { "1" } else { "0" } } });
    let r = crate::workspace_routes::handle_workspace_set(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

/// Off: every message goes straight in, as before 0.47.5. At Claude's rm
/// prompt its text and Enter go in (and answer the prompt, the fault the
/// hold exists for), nothing waits and no state says held.
#[test]
fn with_the_hold_off_a_message_goes_straight_in_as_before() {
    let (mut rig, dir) = workspace_rig("claude");
    set_hold(&dir, false);
    rig.scene("rm");
    let answer = send(&rig, "please rebase");
    assert_eq!((answer["success"].as_bool(), answer.get("state")), (Some(true), None), "{answer}");
    assert_eq!(testing::count(&rig.id()), 0, "nothing waits");
    wait_for("the Enter at the prompt", || rig.events().contains(&Event::Answered));
}

/// On, the default: the same message waits.
#[test]
fn with_the_hold_on_by_default_a_message_waits() {
    let (mut rig, dir) = workspace_rig("claude");
    let project = crate::activity_store::project_for_cwd(&dir.to_string_lossy()).expect("registered").0;
    assert!(k2_core::workspace::settings::hold_messages_at_prompt(&project), "on by default");
    rig.scene("rm");
    assert_held(&send(&rig, "please rebase"));
    assert_untouched(&rig, "a prompt is open");
}

/// Turned off while messages wait: they go in now, in order, the old way
/// (the first answers the prompt, the second is a message), and the log
/// says why.
#[test]
fn turning_the_hold_off_sends_what_waits_in_order_the_old_way() {
    let (mut rig, dir) = workspace_rig("claude");
    rig.scene("rm");
    let (a, first) = send_recorded(&rig, "first");
    let (b, second) = send_recorded(&rig, "second");
    assert_held(&a);
    assert_held(&b);
    assert_untouched(&rig, "a prompt is open");
    set_hold(&dir, false);
    wait_for("both outcomes", || row(&first).delivered && row(&second).delivered);
    assert_eq!(rig.wait_received(1), vec![format!("[from sales · {second}] second")], "the second as a message");
    let ev = rig.events();
    let answered = ev.iter().position(|e| *e == Event::Answered).expect("the first answered the prompt, as before 0.47.5");
    assert!(ev[..answered].iter().any(|e| matches!(e, Event::Key(h) if h.contains(&hex("first")))), "the first went in first: {ev:?}");
    for id in [&first, &second] {
        let r = row(id);
        assert_eq!((r.state.as_deref(), r.branch.as_deref()), (Some("typed_in"), Some(held_messages::BRANCH_TURNED_OFF)), "{id}");
    }
    assert_eq!(testing::count(&rig.id()), 0);
}

fn hex(s: &str) -> String {
    s.bytes().map(|b| format!("{b:02x}")).collect()
}

/// A view attaching at another size resizes the agent's terminal, and the
/// daemon clears its screen for the repaint. A CLI that repaints only on its
/// next input (this fake one) leaves it blank, while its prompt is still
/// open: the hold judges the picture from before the resize, so the prompt
/// still holds, and an idle prompt still lets the message go.
#[test]
fn a_resize_that_blanks_the_screen_never_hides_an_open_prompt() {
    let _db = k2_core::db::scoped_for_test();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    settled(&rig);
    // Fewer rows than the rig's 30: a taller screen would pull the fake's
    // earlier frames back out of the scrollback.
    rig.live.0.resize(39, 20);
    assert!(
        rig.live.visible_text_rows().iter().all(|r| r.trim().is_empty()),
        "the resize cleared the screen; the fake CLI hasn't repainted. The screen ({} resize(s), events {:?}):\n{}",
        rig.live.0.resize_generation(),
        rig.events(),
        rig.screen()
    );
    assert_eq!(crate::prompt_gate::open_prompt_in(&rig.live), Some(crate::prompt_gate::OpenPrompt::Screen), "the prompt from before the resize is still open");
    let answer = send(&rig, "please rebase");
    assert_untouched(&rig, "the prompt is still open behind a blank screen");
    assert_held(&answer);
    rig.live.0.kill();

    let mut idle = Rig::start("claude");
    idle.scene("idle");
    settled(&idle);
    idle.live.0.resize(39, 20);
    assert_eq!(crate::prompt_gate::open_prompt_in(&idle.live), None, "an idle prompt before the resize is not a prompt");
}

/// Wait until the rig's whole scene is on the screen and nothing more comes
/// (`Rig::scene` waits for its first row only): a resize after this clears
/// a finished picture, and the fake CLI never draws again by itself.
fn settled(rig: &Rig) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut last = rig.screen();
    let mut still_since = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let now = rig.screen();
        if now != last {
            last = now;
            still_since = Instant::now();
        } else if still_since.elapsed() >= Duration::from_millis(400) && !now.trim().is_empty() {
            return;
        }
        assert!(Instant::now() < deadline, "the fake CLI never settled:\n{last}");
    }
}
