//! A fresh agy chat's Thread is keyed on its pane until K2 pairs the chat
//! with agy's conversation; pairing moves the Thread to that id and the open
//! view follows. A post whose address was resolved before the pairing and
//! written after it must land on the id, never on the pane key the view
//! just left ("my first message didn't appear", 0.47.5).

use super::*;
use rusqlite::params;

struct FreshChat {
    project_id: String,
    pane: String,
    addr: String,
}

/// A workspace with one fresh agy chat tab named `scientist-agy`: a tab row
/// with no conversation id yet, its ordinal and its name on the pane key.
fn fresh_agy_chat() -> FreshChat {
    crate::vault::ensure_test_vault();
    let handle = format!("pk{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let project_id = uuid::Uuid::new_v4().to_string();
    let pane = format!("pane{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![project_id, handle, format!("/tmp/ovl-rekey-{handle}")],
    )
    .expect("seed project");
    conn.execute(
        "INSERT INTO workspace_tab_sessions (project_id, pane_group_id, agent_name, session_id, command, last_seen_at) \
         VALUES (?1, ?2, ?3, NULL, 'agy', unixepoch())",
        params![project_id, pane, format!("tab-{pane}")],
    )
    .expect("tab row");
    k2_core::workspace_session_handles::allocate_ordinal(&conn, &project_id, &pane).expect("ordinal");
    conn.execute(
        "INSERT INTO chat_session_names (provider, session_id, custom_name, pinned, updated_at) \
         VALUES ('agy', ?1, 'scientist-agy', 0, unixepoch())",
        params![pane],
    )
    .expect("name");
    FreshChat { project_id, pane, addr: format!("{handle}/scientist-agy") }
}

fn thread_bodies(addr: &str) -> (String, Vec<String>) {
    let get = dispatch("/cli/thread", &HashMap::from([("addr".to_string(), addr.to_string())])).expect("GET thread");
    assert_eq!(get.status, "200 OK", "{}", get.body);
    let v: serde_json::Value = serde_json::from_str(&get.body).expect("thread JSON");
    let conv = v["conversation_id"].as_str().unwrap_or_else(|| panic!("conversation_id: {v}")).to_string();
    let bodies = v["items"]
        .as_array()
        .unwrap_or_else(|| panic!("items: {v}"))
        .iter()
        .map(|i| i["doc"]["body"].as_str().unwrap_or_else(|| panic!("body: {i}")).to_string())
        .collect();
    (conv, bodies)
}

#[test]
fn a_post_whose_chat_is_paired_between_resolve_and_write_lands_on_the_conversation() {
    let chat = fresh_agy_chat();
    let (before, empty) = thread_bodies(&chat.addr);
    assert_eq!(before, chat.pane, "before pairing the address reads the pane key");
    assert!(empty.is_empty());

    // K2 pairs the chat after the post resolved its address, before it
    // writes (agy_pairing's call).
    let agy_id = uuid::Uuid::new_v4().to_string();
    let (pid, pane, id) = (chat.project_id.clone(), chat.pane.clone(), agy_id.clone());
    post_rekey::before_next_write(move || {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::sidecar::adopt_conversation(&conn, &pid, &pane, "agy", &id).expect("pair the chat");
    });
    let resp = dispatch_post(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": chat.addr, "text": "hello agy" }).to_string().as_bytes(),
    );
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    let posted: serde_json::Value = serde_json::from_str(&resp.body).expect("post JSON");
    assert_eq!(posted["conversation_id"], agy_id.as_str(), "the post lands on the paired conversation: {posted}");

    // What the view (now on the id) and a reopen read: the message.
    let (after, bodies) = thread_bodies(&chat.addr);
    assert_eq!(after, agy_id);
    assert_eq!(bodies, ["hello agy"]);
    // Nothing stranded on the pane key.
    let db = k2_core::db::shared();
    let conn = db.lock();
    assert!(k2_core::overlay::catalog::get(&conn, &chat.pane).expect("catalog").is_none(), "no Thread on the pane key");
    drop(conn);
    assert!(k2_core::overlay::read_thread(&chat.pane, 0).expect("pane Thread").is_empty());
}

#[test]
fn a_post_to_a_chat_paired_before_it_resolved_is_unchanged() {
    let chat = fresh_agy_chat();
    let agy_id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::sidecar::adopt_conversation(&conn, &chat.project_id, &chat.pane, "agy", &agy_id).expect("pair");
    }
    let resp = dispatch_post(
        "/cli/thread/post",
        &HashMap::new(),
        serde_json::json!({ "addr": chat.addr, "text": "after pairing" }).to_string().as_bytes(),
    );
    assert_eq!(resp.status, "200 OK", "{}", resp.body);
    let posted: serde_json::Value = serde_json::from_str(&resp.body).expect("post JSON");
    assert_eq!(posted["conversation_id"], agy_id.as_str(), "{posted}");
    assert_eq!(thread_bodies(&chat.addr), (agy_id, vec!["after pairing".to_string()]));
}
