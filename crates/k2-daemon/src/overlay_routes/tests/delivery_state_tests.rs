//! thread-delivery-state-v1 (0.47.5): a person's Thread message says while
//! it waits for the agent, to everyone, in the same frame with the same seq.

use super::*;
use crate::held_messages_tests::rig::Rig;
use std::time::{Duration, Instant};

fn doc_of(handle: &str, id: &str) -> serde_json::Value {
    let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", handle)])).expect("GET /cli/thread"));
    let item = snap["items"].as_array().expect("items").iter().find(|i| i["id"] == id).cloned();
    item.unwrap_or_else(|| panic!("{id} not in the Thread read: {snap}"))["doc"].clone()
}

/// The frames this message sent, each as `(seq, its delivery state)`.
fn frames_of(rx: &mut tokio::sync::broadcast::Receiver<OverlayFrame>, id: &str) -> Vec<(i64, Option<String>)> {
    let mut out = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(f) if f.id == id => out.push((f.seq, f.doc.and_then(|d| d.delivery).map(|d| d.state))),
            Ok(_) | Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
            Err(_) => return out,
        }
    }
}

#[test]
fn a_persons_message_says_it_waits_then_says_nothing() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlheld{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let posted = json_body(&dispatch_post_as(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": handle, "text": "are the tests green?", "via": "compose" }).to_string().as_bytes(),
        "owner",
    ));
    let (id, seq) = (posted["id"].as_str().expect("id").to_string(), posted["seq"].as_i64().expect("seq"));
    assert!(doc_of(&handle, &id).get("delivery").is_none(), "nothing to say at first");

    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let mut rx = crate::overlay_ws::subscribe();
    let before = chrono::Utc::now().timestamp_millis();
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&rig.id(), &format!("[thread:{handle}] are the tests green?"), "owner", "", false, Duration::from_secs(1), "compose")
    });
    assert!(r.success && r.held() && !r.delivered(), "{r:?}");
    let d = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!(d["state"], "held_at_prompt", "{d}");
    assert!(d["since"].as_i64().is_some_and(|t| t >= before && t <= before + 60_000), "milliseconds: {d}");
    assert_eq!(frames_of(&mut rx, &id), vec![(seq, Some("held_at_prompt".to_string()))], "its own frame, same seq");

    rig.scene("idle");
    assert_eq!(rig.wait_received(1).len(), 1);
    let deadline = Instant::now() + Duration::from_secs(10);
    while doc_of(&handle, &id).get("delivery").is_some() {
        assert!(Instant::now() < deadline, "the field never went: {}", doc_of(&handle, &id));
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(frames_of(&mut rx, &id), vec![(seq, None)], "gone once it is typed in");
}

fn posted_message(handle: &str, body: serde_json::Value) -> CliResponse {
    let mut b = serde_json::json!({ "addr": handle, "via": "compose" });
    for (k, v) in body.as_object().expect("object") {
        b[k] = v.clone();
    }
    dispatch_post_as("/cli/thread/post", &HashMap::new(), b.to_string().as_bytes(), "owner")
}

/// What a delta read after `seq` says changed, for `id`.
fn changed_since(handle: &str, seq: i64, id: &str) -> Option<serde_json::Value> {
    let at = seq.to_string();
    let v = json_body(&dispatch("/cli/thread", &params_of(&[("addr", handle), ("after_seq", at.as_str())])).expect("delta read"));
    v["changed"].as_array().expect("changed").iter().find(|i| i["id"] == id).map(|i| i["doc"].clone())
}

/// A client that was closed, or only reads deltas, learns each change, the
/// field's removal too: the conversation's rev rises and the delta read
/// names the message.
#[test]
fn every_change_raises_the_rev_and_is_in_the_delta_read() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlrev{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let posted = json_body(&posted_message(&handle, serde_json::json!({ "text": "hello" })));
    let (id, seq) = (posted["id"].as_str().expect("id").to_string(), posted["seq"].as_i64().expect("seq"));
    let mut rev = crate::overlay_ws::conv_rev(&conv);
    for (state, want) in [(Some("held_at_prompt"), Some("held_at_prompt")), (None, None), (Some("held_at_prompt"), Some("held_at_prompt")), (Some("failed"), Some("failed"))] {
        set_delivery_state(&handle, &id, state, None).expect("set");
        let now = crate::overlay_ws::conv_rev(&conv);
        assert!(now > rev, "{state:?}: the rev rises ({rev} -> {now})");
        rev = now;
        let doc = changed_since(&handle, seq, &id).unwrap_or_else(|| panic!("{state:?}: not in the delta read"));
        assert_eq!(doc.get("delivery").and_then(|d| d["state"].as_str()), want, "{doc}");
    }
}

/// One way to send it again: a message that ended `failed` (or in the
/// inbox) gets no "didn't take it" notice with its own Send again.
#[test]
fn a_held_message_that_ends_posts_no_notice() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlone{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let id = json_body(&posted_message(&handle, serde_json::json!({ "text": "hello" })))["id"].as_str().expect("id").to_string();
    let mut rig = Rig::start("claude");
    rig.scene("rm");
    let r = crate::held_messages::for_thread(&handle, Some(&id), || {
        crate::workspace_msg::deliver_live_with_via(&rig.id(), &format!("[thread:{handle}] hello"), "owner", "", false, Duration::from_secs(1), "compose")
    });
    assert!(r.held(), "{r:?}");
    crate::held_messages::testing::age(&rig.id(), k2_core::msg_hold::HELD_MAX_AGE_MS + 1);
    let deadline = Instant::now() + Duration::from_secs(20);
    // The rig's folder is no workspace: it reaches nowhere.
    while doc_of(&handle, &id)["delivery"]["state"] != "failed" {
        assert!(Instant::now() < deadline, "never failed: {}", doc_of(&handle, &id));
        std::thread::sleep(Duration::from_millis(50));
    }
    // Why, in sentences, with none of the message's own words.
    assert_eq!(doc_of(&handle, &id)["delivery"]["reason"], "The agent didn't take it within 24 hours. Its workspace isn't on this server any more.");
    let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", &handle)])).expect("GET /cli/thread"));
    let items = snap["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "the message itself is the only sign: {snap}");
}

/// Sending it again is a new post, and a file that has gone refuses the
/// whole post by name: nothing is dropped.
#[test]
fn sending_again_with_a_missing_file_is_refused_by_name() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlfile{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let root = std::path::PathBuf::from(crate::thread_attachments::project_root(&project_id).expect("root"));
    std::fs::create_dir_all(&root).expect("workspace");
    std::fs::write(root.join("plan.md"), "the plan").expect("file");
    let again = serde_json::json!({ "text": "with its files", "attachments": [{ "path": "plan.md" }, { "path": "numbers.csv" }] });
    let r = posted_message(&handle, again);
    assert!(!r.status.starts_with("200"), "{}", r.body);
    let v = json_body(&r);
    assert!(v.to_string().contains("numbers.csv is not a file in this workspace (missing, or a folder)"), "{v}");
    let snap = json_body(&dispatch("/cli/thread", &params_of(&[("addr", &handle)])).expect("GET /cli/thread"));
    assert_eq!(snap["items"].as_array().map(Vec::len), Some(0), "nothing was posted: {snap}");
}

/// `in_inbox` and `failed` never change afterwards, a deleted message says
/// nothing, and a state said twice sends one frame.
#[test]
fn a_final_state_stays_and_a_repeat_sends_nothing() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlfinal{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    for last in ["in_inbox", "failed"] {
        let posted = json_body(&dispatch_post_as(
            "/cli/thread/post",
            &HashMap::new(),
            serde_json::json!({ "addr": handle, "text": format!("one {last}"), "via": "compose" }).to_string().as_bytes(),
            "owner",
        ));
        let id = posted["id"].as_str().expect("id").to_string();
        let mut rx = crate::overlay_ws::subscribe();
        for state in [Some("held_at_prompt"), Some("held_at_prompt"), Some(last), None, Some("held_at_prompt")] {
            set_delivery_state(&handle, &id, state, None).expect("set");
        }
        assert_eq!(doc_of(&handle, &id)["delivery"]["state"], last);
        let states: Vec<_> = frames_of(&mut rx, &id).into_iter().map(|(_, s)| s).collect();
        assert_eq!(states, vec![Some("held_at_prompt".to_string()), Some(last.to_string())]);
    }
    assert!(crate::boot_status::features().contains(&"thread-delivery-state-v1"), "clients can tell the server says it");
}

/// `reason` rides a final state only, on one line, at most 200 characters.
#[test]
fn a_reason_is_for_a_final_state_and_is_cut() {
    use k2_core::overlay::doc::{DocDelivery, DELIVERY_REASON_MAX_CHARS};
    let wire = |d: &DocDelivery| serde_json::to_value(d).expect("json");
    let plain = wire(&DocDelivery::now("failed", None));
    assert!(plain.get("reason").is_none(), "nothing to add, no field: {plain}");
    assert!(wire(&DocDelivery::now("failed", Some("  "))).get("reason").is_none());
    for waiting in ["held_at_prompt", "held_in_turn"] {
        assert!(wire(&DocDelivery::now(waiting, Some("why"))).get("reason").is_none(), "{waiting}");
    }
    assert_eq!(wire(&DocDelivery::now("in_inbox", Some("Its folder\n can't be\twritten.")))["reason"], "Its folder can't be written.");
    let fits = "é".repeat(DELIVERY_REASON_MAX_CHARS);
    assert_eq!(DocDelivery::now("failed", Some(&fits)).reason.as_deref(), Some(fits.as_str()));
    let cut = DocDelivery::now("failed", Some(&"é".repeat(DELIVERY_REASON_MAX_CHARS + 1))).reason.expect("reason");
    assert_eq!(cut.chars().count(), DELIVERY_REASON_MAX_CHARS);
    assert!(cut.ends_with('…'));
}

/// A kept message that can't be read after a restart: its Thread message
/// says it failed instead of waiting for ever.
#[test]
fn a_kept_message_that_cant_be_read_back_is_failed_on_the_thread() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlbad{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let id = json_body(&posted_message(&handle, serde_json::json!({ "text": "hello" })))["id"].as_str().expect("id").to_string();
    set_delivery_state(&handle, &id, Some("held_at_prompt"), None).expect("held");
    let db = k2_core::db::shared();
    let key = uuid::Uuid::new_v4().to_string();
    let body = serde_json::json!({ "session": "s", "thread": { "addr": handle, "doc_id": id } }).to_string();
    let rows = {
        let conn = db.lock();
        k2_core::delivery_journal::record_held(&conn, &key, "s", &body, 1).expect("keep");
        vec![k2_core::delivery_journal::get(&conn, &key).expect("get").expect("row")]
    };
    assert_eq!(crate::held_messages::restore(&db, rows), 0, "nothing to wait for");
    let d = doc_of(&handle, &id)["delivery"].clone();
    assert_eq!(d["state"], "failed", "{d}");
    assert!(d["reason"].as_str().is_some_and(|r| r.ends_with("restarted and couldn't read it back.")), "{d}");
    assert_eq!(k2_core::delivery_journal::get(&db.lock(), &key).expect("get"), None, "dropped");
}
