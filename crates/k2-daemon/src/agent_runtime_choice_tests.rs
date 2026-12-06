//! Steward M1 (2026-12-04): a preset an agent chose never hands it the
//! owner's secrets. The record (who chose), the spawn seam (`owner_env`)
//! and the vault end to end, and the own-workspace doors that write it.

use std::collections::HashMap;

use k2_vault::{Actor, Delivery, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
use serde_json::{json, Value};

use super::*;
use crate::session_token::HookPrincipal;

/// A registered workspace with a folder under the temp home.
fn workspace(home: &std::path::Path, tag: &str) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let path = home.join(&handle);
    std::fs::create_dir_all(&path).expect("folder");
    let path = path.to_string_lossy().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, path],
    )
    .expect("seed project");
    (id, path)
}

fn passport(id: &str) -> HookPrincipal {
    HookPrincipal { workspace_uuid: id.to_string(), agent_address: "own".to_string() }
}

#[test]
fn a_passports_choice_marks_the_workspace_and_a_persons_clears_it() {
    let _home = crate::test_support::TempHome::new();
    let (a, b) = ("ws-choice-a", "ws-choice-b");
    assert!(owner_chose(a) && owner_chose(b), "no record: the owner's");
    set(a, true).expect("mark");
    assert!(!owner_chose(a), "an agent's pick is never the owner's");
    assert!(owner_chose(b), "another workspace is untouched");
    set(a, false).expect("clear");
    assert!(owner_chose(a), "a person's pick clears the mark");
}

#[test]
fn an_unreadable_record_fails_closed() {
    let _home = crate::test_support::TempHome::new();
    // TempHome makes `.k2`; brand k5 beside an undecided K2 home reads
    // `~/.k5`, which only the code's own writes create: make the record's
    // folder before writing it by hand.
    std::fs::create_dir_all(file().parent().expect("the record's folder")).expect("create the home");
    std::fs::write(file(), "not json").expect("write");
    assert!(set("ws-any", true).is_err(), "never overwritten: the other workspaces' marks would go");
    assert_eq!(std::fs::read_to_string(file()).expect("read"), "not json");
    assert!(!owner_chose("ws-any"), "a malformed record: every workspace reads as agent-chosen");
    let env = HashMap::from([("K".to_string(), "k2v://server/X".to_string())]);
    assert!(owner_env("ws-any", true, &env).is_empty());
}

/// The Steward's scenario: the owner's preset carries a `k2v://` server
/// reference; chosen by an agent passport it resolves to nothing without a
/// grant; chosen by a person it resolves as before.
#[test]
fn a_preset_secret_chosen_by_an_agent_needs_a_grant_and_the_owners_choice_still_resolves() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let v = crate::vault::ensure_test_vault();
    let ws = uuid::Uuid::new_v4().to_string();
    let name = format!("M1_PRESET_{}", uuid::Uuid::new_v4().simple().to_string()[..10].to_ascii_uppercase());
    let value = format!("k2test_{}", uuid::Uuid::new_v4().simple());
    let mut r = PutRequest::new(Namespace::User, Scope::server(), &name, Kind::ApiKey);
    r.hosts = vec!["api.example.com".into()];
    r.default_delivery = Some(Delivery::Fetch);
    r.delivery_ceiling = Some(Delivery::Env);
    v.put(r, SecretBytes::from_slice(value.as_bytes()), &Actor::Owner).expect("put server secret");
    let preset = HashMap::from([("OPENAI_API_KEY".to_string(), format!("k2v://server/{name}"))]);

    // The agent chose the preset: not owner-set, no grant, nothing.
    set(&ws, true).expect("mark");
    let mut env = preset.clone();
    let refs = crate::vault::spawn::SpawnRefs { owner_env: owner_env(&ws, true, &preset), ..Default::default() };
    let out = crate::vault::spawn::materialize(&mut env, &ws, "s-agent-pick", true, &refs);
    assert!(!env.contains_key("OPENAI_API_KEY"), "the agent's pick gets no secret: {env:?}");
    assert!(!env.values().any(|x| x == &value), "the value never reaches the env");
    assert!(out.skipped.iter().any(|s| s == "OPENAI_API_KEY: not_granted"), "{out:?}");

    // A person chose it: the owner's preset resolves as before.
    set(&ws, false).expect("clear");
    let mut env = preset.clone();
    let refs = crate::vault::spawn::SpawnRefs { owner_env: owner_env(&ws, true, &preset), ..Default::default() };
    let out = crate::vault::spawn::materialize(&mut env, &ws, "s-owner-pick", true, &refs);
    assert_eq!(env.get("OPENAI_API_KEY").map(String::as_str), Some(value.as_str()), "{out:?}");
}

/// The doors that write the record: `/cli/workspace/set` `default_agent`
/// through an agent passport marks it, a person's write clears it; a main
/// chat pin through the passport must name one of its own conversations.
#[test]
fn the_own_workspace_doors_record_who_chose() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let (id, path) = workspace(home.path(), "m1own");
    let body = json!({ "project": path, "fields": { "default_agent": "someones-preset" } }).to_string();
    let r = crate::own_workspace_routes::serve("/cli/workspace/set", true, &HashMap::new(), body.as_bytes(), &passport(&id));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!owner_chose(&id), "the agent chose default_agent");

    let r = crate::workspace_routes::handle_workspace_set(body.as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(owner_chose(&id), "a person set it again (the same value): the owner's now");

    let params: HashMap<String, String> = [
        ("project".to_string(), path.clone()),
        ("session_id".to_string(), uuid::Uuid::new_v4().to_string()),
        ("provider".to_string(), "claude".to_string()),
    ]
    .into();
    let r = crate::own_workspace_routes::serve("/cli/workspace/set-chat-session", true, &params, b"", &passport(&id));
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!((r.status, v["error"]["code"].as_str()), ("403 Forbidden", Some("own_workspace_only")), "{v}");
    assert!(owner_chose(&id), "a refused pin records nothing");
}

#[test]
fn a_bad_default_model_is_refused_for_everyone() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let (_, path) = workspace(home.path(), "m1model");
    for bad in ["--dangerously-skip-permissions", "opus; rm -rf", "a b"] {
        let body = json!({ "project": path, "fields": { "default_model": bad } }).to_string();
        let r = crate::workspace_routes::handle_workspace_set(body.as_bytes());
        assert_eq!(r.status, "400 Bad Request", "{bad}: {}", r.body);
    }
    let body = json!({ "project": path, "fields": { "default_model": "claude-opus-5-5" } }).to_string();
    let r = crate::workspace_routes::handle_workspace_set(body.as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

/// The record is written owner-only (0600) through a temp file and a
/// rename: no temp file is left beside it.
#[cfg(unix)]
#[test]
fn the_record_is_owner_only_and_written_whole() {
    use std::os::unix::fs::PermissionsExt;
    let _home = crate::test_support::TempHome::new();
    set("ws-mode", true).expect("mark");
    let path = file();
    let mode = std::fs::metadata(&path).expect("the record").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "owner-only");
    let dir = path.parent().expect("parent");
    let name = path.file_name().expect("name").to_string_lossy().to_string();
    let strays: Vec<String> = std::fs::read_dir(dir)
        .expect("read dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().to_string())
        .filter(|n| n != &name && n.contains(&name))
        .collect();
    assert!(strays.is_empty(), "no temp file left: {strays:?}");
    assert!(!owner_chose("ws-mode"));
}

/// Steward note (2026-12-05): when the mark can't be written, an agent's
/// choice is refused and nothing changes (applied unmarked it would read
/// as the person's and unlock the preset's secrets). A person's choice
/// still applies (its mark-clear failing only leaves it agent-chosen).
#[test]
fn an_agents_choice_is_refused_when_its_mark_cant_be_written() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let (id, path) = workspace(home.path(), "m1fail");
    let stored = || -> Option<String> {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT default_agent FROM projects WHERE id = ?1", rusqlite::params![id], |r| r.get(0)).expect("row")
    };
    std::fs::create_dir_all(file()).expect("a directory where the record goes: every write fails");
    let body = json!({ "project": path, "fields": { "default_agent": "someones-preset" } }).to_string();
    let r = crate::own_workspace_routes::serve("/cli/workspace/set", true, &HashMap::new(), body.as_bytes(), &passport(&id));
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!((r.status, v["error"]["code"].as_str()), ("503 Service Unavailable", Some("agent_choice_not_recorded")), "{v}");
    assert_eq!(stored(), None, "nothing changed");
    assert!(!owner_chose(&id), "and the workspace reads as agent-chosen (fail closed)");

    let r = crate::workspace_routes::handle_workspace_set(body.as_bytes());
    assert_eq!(r.status, "200 OK", "a person's choice still applies: {}", r.body);
    assert_eq!(stored().as_deref(), Some("someones-preset"));
}
