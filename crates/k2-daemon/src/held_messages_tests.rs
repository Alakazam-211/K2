//! A message never answers an open prompt: with a
//! permission prompt or a question on the agent's screen nothing at all is
//! typed, and the message goes in once, in order, when it is answered.

mod rig;

use std::time::Duration;

use rig::{Event, Rig};

use crate::workspace_msg::{deliver_live, DEFAULT_WAKE_TIMEOUT};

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
