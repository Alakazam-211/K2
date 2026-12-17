//! The Thread routes while the store's disk is full, and after: a post, an
//! ask and a read each answer at once, in words; nothing that was refused
//! is on the Thread, on the live bus or typed to the agent; and the same
//! post sent again once there is room is stored once.

use super::*;
use k2_core::overlay::store::{self, DiskMode};

fn until_healed() {
    let at = std::time::Instant::now();
    while store::trouble().is_some() {
        assert!(at.elapsed() < std::time::Duration::from_secs(20), "never healed: {:?}", store::trouble());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// `500 store` with a hint a person can act on.
fn refused(r: &CliResponse) -> String {
    assert_eq!(r.status, "500 Internal Server Error", "{}", r.body);
    let body = json_body(r);
    assert_eq!(body["error"]["code"], "store", "{body}");
    let hint = body["error"]["hint"].as_str().expect("hint").to_string();
    assert!(hint.contains("Nothing was saved"), "{hint}");
    assert!(!hint.contains("re-open the database"), "{hint}");
    hint
}

#[test]
fn a_full_disk_is_said_in_words_and_nothing_refused_shows_up_later() {
    let _keys = crate::client_msg_id::test_lock();
    let disk = store::scoped_for_test();
    let handle = format!("ovlfull{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let post = |text: &str, key: &str| {
        let body = serde_json::json!({ "addr": handle, "text": text, "via": "compose", "clientMsgId": key });
        post_json("/cli/thread/post", &HashMap::new(), body)
    };
    let read = || dispatch("/cli/thread", &params_of(&[("addr", &handle)])).expect("GET /cli/thread");
    let on_thread = || -> Vec<String> {
        let r = read();
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let items = json_body(&r)["items"].as_array().expect("items").clone();
        items.iter().map(|i| i["doc"]["body"].as_str().unwrap_or_default().to_string()).collect()
    };
    let key = || format!("cm_{}", uuid::Uuid::new_v4().simple());
    assert_eq!(post("before", &key()).status, "200 OK");

    let mut frames = crate::overlay_ws::subscribe();
    let mark = uuid::Uuid::new_v4().to_string();
    let (late, late_key) = (format!("late {mark}"), key());
    disk.disk(DiskMode::SyncFails);
    let hint = refused(&post(&late, &late_key));
    assert!(hint.contains("Input/output error"), "the system's own words are in it: {hint}");
    // Closed now, and refused at once, an ask and a read too.
    for r in [
        post(&late, &late_key),
        post_json("/cli/thread/ask", &passport_params(&project_id, &handle), serde_json::json!({ "addr": handle, "prompt": late, "options": ["Yes"] })),
        read(),
    ] {
        let hint = refused(&r);
        assert!(hint.starts_with("Threads are paused after a disk error"), "{hint}");
    }
    while let Ok(f) = frames.try_recv() {
        assert_ne!(f.conversation_id.as_deref(), Some(conv.as_str()), "a refused post is on no live view: {f:?}");
    }
    assert!(!recorded_injects().iter().any(|l| l.contains(&mark)), "the agent never gets a refused post");

    disk.disk(DiskMode::Works);
    until_healed();
    assert_eq!(on_thread(), ["before"], "nothing refused is there");
    // The app's retry of the same message: stored once, and a repeat says so.
    let again = post(&late, &late_key);
    assert_eq!(again.status, "200 OK", "{}", again.body);
    assert!(json_body(&again).get("duplicate").is_none(), "the refused try left no key behind: {}", again.body);
    assert_eq!(json_body(&post(&late, &late_key))["duplicate"], true);
    assert_eq!(on_thread(), ["before".to_string(), late]);
}

/// The rule: only a failure of the store is `500 store`; a refusal by rule
/// keeps its own status and code, whatever its words say. Both are asked of
/// the same routes, with the disk working and failing.
#[test]
fn only_a_store_failure_is_answered_as_store() {
    let disk = store::scoped_for_test();
    let handle = format!("ovlrule{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let call = |route: &str, mut body: serde_json::Value| {
        body["addr"] = serde_json::json!(handle);
        post_json(route, &HashMap::new(), body)
    };
    let ask = || call("/cli/thread/ask", serde_json::json!({ "prompt": "Go?", "options": "Yes;No", "from": "k2" }));
    let asked = ask();
    assert_eq!(asked.status, "200 OK", "{}", asked.body);
    let card = json_body(&asked)["id"].as_str().expect("id").to_string();
    let answer = |a: &str| call("/cli/thread/answer", serde_json::json!({ "id": card, "answer": a }));
    let dismiss = || call("/cli/thread/void", serde_json::json!({ "id": card }));

    assert_error_code(&answer("Perhaps"), "400 Bad Request", "usage");
    assert_error_code(&call("/cli/thread/secret", serde_json::json!({ "name": "not a name" })), "400 Bad Request", "usage");

    // The same calls when the write fails, then while the store is closed.
    disk.disk(DiskMode::SyncFails);
    refused(&answer("Yes"));
    for r in [answer("Yes"), dismiss(), ask()] {
        refused(&r);
    }
    disk.disk(DiskMode::Works);
    until_healed();

    // Not answered by the refused tries; answered once, then final.
    assert_eq!(answer("Yes").status, "200 OK");
    assert_error_code(&answer("No"), "409 Conflict", "card_not_pending");
    assert_error_code(&dismiss(), "409 Conflict", "card_not_pending");

    // Words are not looked at: a rule may say that nothing was saved.
    let rule = card_error(overlay::CardError::refused("Not running. Nothing was saved."));
    assert_error_code(&rule, "400 Bad Request", "usage");
    let failed = card_error(overlay::CardError::Store("not pending".into()));
    assert_error_code(&failed, "500 Internal Server Error", "store");
}

/// A secret the vault took whose card can't be marked: the person is told
/// it is saved, so nobody sends it twice.
#[test]
fn a_saved_secret_is_not_called_unsaved_when_its_card_can_not_be_marked() {
    let disk = store::scoped_for_test();
    let handle = format!("ovlsec{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let body = serde_json::json!({ "addr": handle, "name": "DISK_TOKEN", "prompt": "token", "from": "k2", "for": "api.example.com" });
    let asked = post_json("/cli/thread/secret", &HashMap::new(), body);
    assert_eq!(asked.status, "200 OK", "{}", asked.body);
    let card = json_body(&asked)["id"].as_str().expect("id").to_string();
    disk.disk(DiskMode::SyncFails);
    let r = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": card, "secret": "s3cret-value" }));
    disk.disk(DiskMode::Works);
    assert_error_code(&r, "500 Internal Server Error", "store");
    let hint = json_body(&r)["error"]["hint"].as_str().expect("hint").to_string();
    assert!(hint.contains("DISK_TOKEN is saved in the vault"), "{hint}");
    assert!(!hint.contains("Nothing was saved") && !r.body.contains("s3cret-value"), "{hint}");
    until_healed();
}
