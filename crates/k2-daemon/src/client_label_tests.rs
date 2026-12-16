//! A client's own label on `/cli/sessions/v2/spawn` (`crate::client_label`).
//!
//! Field case (0.47.5-rc.4, 12-15): the Companion spawned codex as
//! `agent_name: "1"`. The session got no address and no pane group, so
//! `whoami` inside it could not name itself, and the owner's Thread
//! message to `k2/1` woke a different, older claude sidecar (number 1).
//!
//! Headless: temp `$HOME`, agent CLIs are `cat` shims (`--help` exits), no
//! real CLI.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::client_label;
use crate::v2_spawn::{handle_v2_close, handle_v2_spawn_opened};

struct Env {
    home: crate::test_support::TempHome,
    _shim: k2_core::test_env::AgentShim,
}

fn setup() -> Env {
    let home = crate::test_support::TempHome::short();
    k2_core::db::init_for_tests();
    let shim = k2_core::test_env::AgentShim::with_body("[ \"$1\" = \"--help\" ] && exit 0\nexec cat");
    Env { home, _shim: shim }
}

impl Drop for Env {
    fn drop(&mut self) {
        for (key, s) in crate::v2_session_map::snapshot() {
            if s.cwd.as_ref().is_some_and(|p| p.starts_with(self.home.path())) {
                crate::v2_session_map::unregister(&key);
                s.kill();
            }
        }
    }
}

struct Ws {
    id: String,
    path: String,
    handle: String,
}

fn seed_ws(env: &Env, handle: &str) -> Ws {
    let dir = env.home.path().join(handle);
    std::fs::create_dir_all(&dir).expect("workspace dir");
    let path = dunce::canonicalize(&dir).expect("canonical dir").to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, path],
    )
    .expect("seed project");
    conn.execute(
        "INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')",
        rusqlite::params![uuid::Uuid::new_v4().to_string(), id],
    )
    .expect("seed workspaces row");
    let handle = k2_core::workspace_session_handles::workspace_address_name(&conn, &id).expect("workspace handle");
    Ws { id, path, handle }
}

/// The phone's call: a person's door (owner token), its label, an agent CLI.
fn phone_spawn(ws: &Ws, label: &str, command: &str) -> (String, Value) {
    phone_body(json!({ "agent_name": label, "cwd": ws.path, "command": command, "args": [], "label": label }))
}

fn phone_body(body: Value) -> (String, Value) {
    let r = handle_v2_spawn_opened(body.to_string().as_bytes(), true, None, Some("owner".to_string()));
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body));
    (r.status.to_string(), v)
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_else(|| panic!("{k} is not a string: {v}"))
}

fn live(key: &str) -> std::sync::Arc<k2_core::terminal::DaemonPtySession> {
    crate::v2_session_map::lookup_by_agent_name(key).unwrap_or_else(|| panic!("{key} is not live"))
}

fn sessions_in(ws: &Ws) -> usize {
    let dir = std::path::PathBuf::from(&ws.path);
    crate::v2_session_map::snapshot()
        .into_iter()
        .filter(|(_, s)| s.cwd.as_ref() == Some(&dir) && s.is_child_alive())
        .count()
}

fn tab_row(ws: &Ws, pane: &str) -> k2_core::db::schema::WorkspaceTabSession {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceTabSession::get(&conn, &ws.id, pane)
        .expect("read tab row")
        .unwrap_or_else(|| panic!("no tab row for pane group {pane}"))
}

fn sidecar_meta(ws: &Ws, pane: &str) -> k2_core::sidecar::SidecarMeta {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::sidecar::meta(&conn, &ws.id, pane).unwrap_or_else(|| panic!("no sidecar meta for {pane}"))
}

/// A sleeping claude sidecar that holds number 1 in `ws` (the field's k2/1).
fn seed_sleeping_sidecar_number_1(ws: &Ws) -> (String, String) {
    let pane = uuid::Uuid::new_v4().to_string();
    let conv = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceTabSession::upsert(
        &conn,
        &k2_core::db::schema::WorkspaceTabSession {
            project_id: ws.id.clone(),
            pane_group_id: pane.clone(),
            agent_name: format!("tab-{pane}"),
            session_id: Some(conv.clone()),
            command: Some("claude".to_string()),
            args_json: Some(json!(["--dangerously-skip-permissions"]).to_string()),
            cwd: Some(ws.path.clone()),
            last_seen_at: 0,
            pinned_cols: None,
            pinned_rows: None,
            pinned_set_by: None,
        },
    )
    .expect("seed sleeping sidecar row");
    let handle = k2_core::workspace_session_handles::ensure_sidecar_handle(
        &conn,
        &ws.id,
        &format!("tab-{pane}"),
        Some("claude"),
        Some(&conv),
        &pane,
    )
    .expect("handle")
    .expect("a tab-* claude row is a sidecar");
    assert_eq!(handle, "1", "the seeded sidecar is number 1");
    (pane, conv)
}

/// (1) A phone-style spawn of codex, claude and gemini under `"1"` is a
/// sidecar: `tab-<pane group>` key, a pane group row, the next number,
/// `address` = what whoami and the roster print, `label` echoed; the CLI
/// sidecar columns are stamped (`createdBy`, and `adopt_since` only for
/// codex, whose conversation the adoption watch then looks for).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_label_spawn_is_a_sidecar_with_an_address_for_every_cli() {
    let env = setup();
    for (i, tool) in ["codex", "claude", "gemini"].into_iter().enumerate() {
        let ws = seed_ws(&env, &format!("lbl{i}"));
        let (status, v) = phone_spawn(&ws, "1", tool);
        assert_eq!(status, "200 OK", "{tool}: {v}");
        let key = str_of(&v, "agentName").to_string();
        let pane = key.strip_prefix("tab-").unwrap_or_else(|| panic!("{tool}: agentName must be a tab-* key: {v}"));
        assert!(uuid::Uuid::parse_str(pane).is_ok(), "{tool}: pane group is a uuid: {v}");
        assert_eq!(v["label"], json!("1"), "{tool}: {v}");
        assert_eq!(v["reused"], json!(false), "{tool}: {v}");
        let address = str_of(&v, "address").to_string();
        assert_eq!(address, format!("{}/1", ws.handle), "{tool}: the first sidecar here is number 1: {v}");
        let sid = str_of(&v, "sessionId").to_string();
        let session = live(&key);
        assert_eq!(session.session_id.to_string(), sid, "{tool}");
        assert!(session.program.as_deref().is_some_and(|p| p.ends_with(tool)), "{tool}: {:?}", session.program);
        assert!(crate::v2_session_map::lookup_by_agent_name("1").is_none(), "{tool}: nothing runs under the bare label");

        // whoami names it (the same rules `k5 whoami` uses).
        assert_eq!(
            crate::cell_identity::sidecar_thread_addr(&ws.id, &sid).as_deref(),
            Some(address.as_str()),
            "{tool}: whoami inside the session"
        );
        // The roster lists it as a sidecar at that address with its pane group.
        let roster = crate::workspace_roster::workspace_roster(
            &ws.id,
            &crate::workspace_roster::RosterOpts { all: true, include_api: false, caller_map_key: None },
        )
        .expect("roster");
        let row = roster
            .rows
            .iter()
            .find(|r| r.agent_name.as_deref() == Some(key.as_str()))
            .unwrap_or_else(|| panic!("{tool}: {key} is not in the roster: {:?}", roster.rows));
        assert_eq!(row.address.as_deref(), Some(address.as_str()), "{tool}: roster address");
        assert_eq!(row.role, "sidecar", "{tool}");
        assert_eq!(row.pane_group_id.as_deref(), Some(pane), "{tool}");

        // The tab row and the CLI sidecar columns.
        let row = tab_row(&ws, pane);
        assert_eq!(row.agent_name, key, "{tool}");
        assert!(row.command.as_deref().is_some_and(|c| c.ends_with(tool)), "{tool}: {:?}", row.command);
        let meta = sidecar_meta(&ws, pane);
        assert_eq!(meta.created_by.as_deref(), Some("owner"), "{tool}");
        assert_eq!(meta.adopt_since.is_some(), tool == "codex", "{tool}: only a discover CLI waits for adoption");
        assert_eq!(client_label::mapped(&ws.id, "1").as_deref(), Some(key.as_str()), "{tool}");

        // (3) The same label again: the same live session.
        let (status, again) = phone_spawn(&ws, "1", tool);
        assert_eq!(status, "200 OK", "{tool}: {again}");
        assert_eq!(again["reused"], json!(true), "{tool}: {again}");
        assert_eq!((str_of(&again, "agentName"), str_of(&again, "sessionId")), (key.as_str(), sid.as_str()), "{tool}");
        assert_eq!((str_of(&again, "address"), str_of(&again, "label")), (address.as_str(), "1"), "{tool}");
        // Attach-only with the label reaches it too.
        let (status, att) = phone_body(json!({ "agent_name": "1", "cwd": ws.path, "attach_only": true }));
        assert_eq!(status, "200 OK", "{tool}: {att}");
        assert_eq!((att["reused"].as_bool(), att["attachOnly"].as_bool()), (Some(true), Some(true)), "{tool}: {att}");
        assert_eq!(str_of(&att, "sessionId"), sid, "{tool}");
        assert_eq!(sessions_in(&ws), 1, "{tool}: one session, never a second");
    }
}

/// (2) A Thread send to the returned address reaches that live sidecar; no
/// second session starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_send_to_the_returned_address_reaches_it_without_a_second_spawn() {
    let env = setup();
    let ws = seed_ws(&env, "lblthread");
    let (status, v) = phone_spawn(&ws, "1", "claude");
    assert_eq!(status, "200 OK", "{v}");
    let key = str_of(&v, "agentName").to_string();
    let sid = str_of(&v, "sessionId").to_string();
    let address = str_of(&v, "address").to_string();
    let marker = format!("lbl-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let r = crate::workspace_msg::deliver_live_with_via(&address, &marker, "owner", "", true, Duration::from_millis(500), "compose");
    assert!(r.success, "deliver to {address}: reason={:?} hint={:?}", r.reason, r.hint);
    assert_eq!(r.target_session_id.as_deref(), Some(sid.as_str()), "{address} reaches the phone's session");
    assert!(!r.woke, "a live sidecar is never woken again");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !live(&key).visible_text_rows().iter().any(|row| row.contains(&marker)) {
        assert!(Instant::now() < deadline, "{marker} never reached {key}: {:?}", live(&key).visible_text_rows());
        std::thread::sleep(Duration::from_millis(50));
    }
    // A Companion without `sidecarSpawnAddress` sends to `<ws>/<agentName>`:
    // that reaches the same sidecar, and its current address is the number.
    let old_style = format!("{}/{key}", ws.handle);
    let r = crate::workspace_msg::deliver_live_with_via(&old_style, "old-phone", "owner", "", true, Duration::from_millis(500), "compose");
    assert!(r.success, "deliver to {old_style}: reason={:?} hint={:?}", r.reason, r.hint);
    assert_eq!(r.target_session_id.as_deref(), Some(sid.as_str()), "{old_style} reaches the phone's session");
    let target = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::resolve_for_delivery(&conn, &ws.id, &key).expect("tab-* name resolves")
    };
    assert_eq!(format!("{}/{}", ws.handle, target.current_handle), address, "it answers at its real address now");
    assert_eq!(sessions_in(&ws), 1, "no second session");
}

/// (4) The label `"1"` while sidecar number 1 sleeps: the phone gets a new
/// sidecar (number 2), the sleeping one is never woken, the phone's later
/// calls with `"1"` reach its own session, and the Thread address `ws/1`
/// still names number 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_label_that_matches_a_sleeping_sidecar_number_never_reaches_it() {
    let env = setup();
    let ws = seed_ws(&env, "lblclash");
    let (old_pane, old_conv) = seed_sleeping_sidecar_number_1(&ws);
    let old_key = format!("tab-{old_pane}");

    let (status, v) = phone_spawn(&ws, "1", "codex");
    assert_eq!(status, "200 OK", "{v}");
    let key = str_of(&v, "agentName").to_string();
    assert_ne!(key, old_key, "{v}");
    assert_eq!(str_of(&v, "address"), format!("{}/2", ws.handle), "the next free number, not the sleeping one's: {v}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&old_key).is_none(), "the sleeping sidecar stays asleep");
    let sid = str_of(&v, "sessionId").to_string();

    let (status, again) = phone_spawn(&ws, "1", "codex");
    assert_eq!(status, "200 OK", "{again}");
    assert_eq!((again["reused"].as_bool(), str_of(&again, "sessionId")), (Some(true), sid.as_str()), "{again}");
    let (status, att) = phone_body(json!({ "agent_name": "1", "cwd": ws.path, "attach_only": true }));
    assert_eq!(status, "200 OK", "{att}");
    assert_eq!(str_of(&att, "sessionId"), sid, "the phone's attach reaches its own session: {att}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&old_key).is_none(), "still asleep");

    // The all-digit Thread address stays the sidecar number.
    let target = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace_session_handles::resolve_for_delivery(&conn, &ws.id, "1").expect("ws/1 resolves")
    };
    assert_eq!(target.conversation_key, old_conv, "{}/1 is still sidecar number 1", ws.handle);
    assert_eq!(sessions_in(&ws), 1, "one session: the phone's");
}

/// (5) Two workspaces, each with the label `"1"`: two sidecars, each in its
/// own workspace; a repeat in one reuses its own, never the other's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_workspaces_each_with_label_1_keep_their_own_sidecar() {
    let env = setup();
    let a = seed_ws(&env, "lbla");
    let b = seed_ws(&env, "lblb");
    let (sa, va) = phone_spawn(&a, "1", "codex");
    let (sb, vb) = phone_spawn(&b, "1", "codex");
    assert_eq!((sa.as_str(), sb.as_str()), ("200 OK", "200 OK"), "{va} {vb}");
    assert_eq!(vb["reused"], json!(false), "b's label never reuses a's session: {vb}");
    assert_ne!(str_of(&va, "agentName"), str_of(&vb, "agentName"));
    assert_eq!(str_of(&va, "address"), format!("{}/1", a.handle), "{va}");
    assert_eq!(str_of(&vb, "address"), format!("{}/1", b.handle), "{vb}");
    assert_eq!(live(str_of(&va, "agentName")).cwd.as_deref(), Some(std::path::Path::new(&a.path)));
    assert_eq!(live(str_of(&vb, "agentName")).cwd.as_deref(), Some(std::path::Path::new(&b.path)));
    let (_, va2) = phone_spawn(&a, "1", "codex");
    assert_eq!((va2["reused"].as_bool(), str_of(&va2, "sessionId")), (Some(true), str_of(&va, "sessionId")), "{va2}");
    let (_, vb2) = phone_spawn(&b, "1", "codex");
    assert_eq!((vb2["reused"].as_bool(), str_of(&vb2, "sessionId")), (Some(true), str_of(&vb, "sessionId")), "{vb2}");
    assert!(crate::v2_session_map::lookup_by_agent_name("1").is_none(), "no global `1` key");

    // A close by the label with no `cwd`: two workspaces have it live, so it
    // names neither; with a `cwd` it closes that workspace's only; then one
    // is left and the bare label names it.
    let close = |body: Value| -> Value {
        let r = handle_v2_close(body.to_string().as_bytes());
        assert_eq!(r.status, "200 OK", "{}", r.body);
        serde_json::from_str(&r.body).expect("close json")
    };
    let (ka, kb) = (str_of(&va, "agentName").to_string(), str_of(&vb, "agentName").to_string());
    assert_eq!(close(json!({ "agent_name": "1", "force": true }))["closed"], json!(false), "ambiguous: neither closes");
    assert!(live(&ka).is_child_alive() && live(&kb).is_child_alive(), "both still run");
    assert_eq!(close(json!({ "agent_name": "1", "cwd": a.path, "force": true }))["closed"], json!(true));
    assert!(crate::v2_session_map::lookup_by_agent_name(&ka).is_none(), "a's closed");
    assert!(live(&kb).is_child_alive(), "b's untouched");
    assert_eq!(close(json!({ "agent_name": "1", "force": true }))["closed"], json!(true), "one left: the label names it");
    assert!(crate::v2_session_map::lookup_by_agent_name(&kb).is_none(), "b's closed");
}

/// Review P1-1: a reuse never brings an ended session back. A reuse-only
/// spawn of a key with nothing live, or a live one running another
/// program, is `404 session_not_live` and starts, stops and recovers
/// nothing; a live one running the program is reused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reuse_only_spawn_never_respawns_or_evicts() {
    let env = setup();
    let ws = seed_ws(&env, "lblreuse");
    let (_, v) = phone_spawn(&ws, "1", "codex");
    let key = str_of(&v, "agentName").to_string();
    let sid = str_of(&v, "sessionId").to_string();
    let reuse = |command: &str| {
        let mut r: crate::v2_spawn::SpawnRequest =
            serde_json::from_value(json!({ "agent_name": key, "cwd": ws.path, "command": command })).expect("request");
        r.reuse_only = true;
        let out = crate::v2_spawn::spawn_session(r);
        let v: Value = serde_json::from_str(&out.body).expect("json");
        (out.status, v)
    };
    let (status, v) = reuse("codex");
    assert_eq!(status, "200 OK", "{v}");
    assert_eq!((v["reused"].as_bool(), str_of(&v, "sessionId")), (Some(true), sid.as_str()), "{v}");
    let (status, v) = reuse("claude");
    assert_eq!((status, v["error"].clone()), ("404 Not Found", json!("session_not_live")), "{v}");
    assert_eq!(live(&key).session_id.to_string(), sid, "another program never evicts the live one");

    let s = crate::v2_session_map::unregister(&key).expect("live");
    s.kill();
    let (status, v) = reuse("codex");
    assert_eq!((status, v["error"].clone()), ("404 Not Found", json!("session_not_live")), "{v}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&key).is_none(), "nothing came back under {key}");

    // The label's next spawn makes a new sidecar, never the old key.
    let (_, again) = phone_spawn(&ws, "1", "codex");
    assert_eq!(again["reused"], json!(false), "{again}");
    assert_ne!(str_of(&again, "agentName"), key, "{again}");
}

/// Review P1-2: a Member closes the sidecar its label names: the Member
/// floor judges the live session the label maps to, not the bare label.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_closes_its_label_sidecar_by_the_label() {
    let env = setup();
    use k2_core::connect_users::{self as cu, Role};
    cu::add_user("mo", "a-long-password-1").expect("add member");
    cu::set_role("mo", Role::Member).expect("role");
    let token = cu::create_session("mo");
    let ws = seed_ws(&env, "lblmember");
    let body = json!({ "agent_name": "1", "cwd": ws.path, "command": "codex", "label": "1" });
    let r = handle_v2_spawn_opened(body.to_string().as_bytes(), false, Some("mo".to_string()), Some("login:mo".to_string()));
    assert_eq!(r.status, "200 OK", "a Member's label spawn: {}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    let key = str_of(&v, "agentName").to_string();
    assert!(key.starts_with("tab-"), "{v}");

    let path = "/cli/sessions/v2/close";
    // A label nothing maps to is still refused.
    let unknown = json!({ "agent_name": "5", "cwd": ws.path, "force": true }).to_string();
    assert!(crate::session_origin::body_session_gate(path, Some(&token), unknown.as_bytes()).is_some(), "an unknown label");
    let close = json!({ "agent_name": "1", "cwd": ws.path, "force": true }).to_string();
    assert!(
        crate::session_origin::body_session_gate(path, Some(&token), close.as_bytes()).is_none(),
        "the Member's close by its label passes the floor"
    );
    let r = handle_v2_close(close.as_bytes());
    assert_eq!(serde_json::from_str::<Value>(&r.body).expect("json")["closed"], json!(true), "{}", r.body);
    assert!(crate::v2_session_map::lookup_by_agent_name(&key).is_none(), "closed");
}

/// Review P1-3: the label locks are a fixed set of stripes; any number of
/// labels shares them, and one label's lock is taken and released.
#[test]
fn label_locks_are_a_fixed_set() {
    for i in 0..10_000 {
        let g = client_label::lock("ws", &format!("label-{i}"));
        drop(g);
    }
    let first = client_label::lock("ws", "1");
    drop(first);
    let again = client_label::lock("ws", "1");
    drop(again);
}

/// The label map holds live sessions only: a closed or exited session is
/// forgotten (the label then starts a NEW sidecar, never the old one), and
/// the label under another CLI starts a new sidecar and leaves the running
/// one alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_label_forgets_a_closed_or_exited_session_and_another_cli_gets_its_own() {
    let env = setup();
    let ws = seed_ws(&env, "lbllife");
    let (_, first) = phone_spawn(&ws, "1", "codex");
    let first_key = str_of(&first, "agentName").to_string();

    // Close by the label (the phone's own name for it).
    let r = handle_v2_close(json!({ "agent_name": "1", "cwd": ws.path, "force": true }).to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(serde_json::from_str::<Value>(&r.body).expect("json")["closed"], json!(true), "{}", r.body);
    assert!(crate::v2_session_map::lookup_by_agent_name(&first_key).is_none(), "closed");
    assert_eq!(client_label::mapped(&ws.id, "1"), None, "a closed session is forgotten");

    let (_, second) = phone_spawn(&ws, "1", "codex");
    let second_key = str_of(&second, "agentName").to_string();
    assert_eq!(second["reused"], json!(false), "{second}");
    assert_ne!(second_key, first_key, "a new sidecar, never the closed one");
    assert_eq!(str_of(&second, "address"), format!("{}/2", ws.handle), "{second}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&first_key).is_none(), "the closed one stays closed");

    // New → Claude under the same label while the codex one runs.
    let (_, claude) = phone_spawn(&ws, "1", "claude");
    let claude_key = str_of(&claude, "agentName").to_string();
    assert_eq!(claude["reused"], json!(false), "{claude}");
    assert_ne!(claude_key, second_key, "another CLI never reuses the codex session");
    assert!(live(&claude_key).program.as_deref().is_some_and(|p| p.ends_with("claude")));
    assert!(live(&second_key).is_child_alive(), "the codex sidecar keeps running");
    assert_eq!(client_label::mapped(&ws.id, "1").as_deref(), Some(claude_key.as_str()));

    // The session exits: the label is forgotten with it.
    live(&claude_key).kill();
    let deadline = Instant::now() + Duration::from_secs(10);
    while client_label::mapped(&ws.id, "1").is_some() || client_label::live_key(&ws.id, "1").is_some() {
        assert!(Instant::now() < deadline, "an exited session's label is never forgotten");
        std::thread::sleep(Duration::from_millis(50));
    }
    let (_, third) = phone_spawn(&ws, "1", "claude");
    assert_eq!(third["reused"], json!(false), "{third}");
    assert_ne!(str_of(&third, "agentName"), claude_key, "the exited one is not resurrected");
}

/// K2's own session keys never take the label path, and a label for a
/// program that is no agent CLI keeps today's plain key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn internal_keys_and_shells_keep_todays_path() {
    let env = setup();
    let ws = seed_ws(&env, "lblkeys");
    let pid = ws.id.as_str();
    for name in [
        pid.to_string(),
        uuid::Uuid::new_v4().to_string(),
        "tab-abc".to_string(),
        "api-p-1".to_string(),
        "remote-shell-g-1".to_string(),
        format!("{pid}:hb:nightly"),
        format!("{pid}:agent"),
        "terminal-abc".to_string(),
        "k2-spawn-abc".to_string(),
        "a b".to_string(),
        "a/b".to_string(),
        String::new(),
        "x".repeat(65),
    ] {
        assert!(!client_label::is_client_label(&name, pid), "{name:?} is K2's own key, not a label");
    }
    for name in ["1", "2", "39", "my-chat", "Chat_2.b"] {
        assert!(client_label::is_client_label(name, pid), "{name:?} is a client label");
    }

    // A heartbeat key with an agent CLI keeps its own key: no address, no label.
    let hb = format!("{pid}:hb:nightly");
    let (status, v) = phone_body(json!({ "agent_name": hb, "cwd": ws.path, "command": "claude" }));
    assert_eq!(status, "200 OK", "{v}");
    assert_eq!(str_of(&v, "agentName"), hb, "{v}");
    assert!(v.get("address").is_none() && v.get("label").is_none(), "{v}");
    // A program that is no agent CLI, under a label, stays a plain key (no
    // sidecar). Under the shim dir, every program resolves there only.
    k2_core::test_env::write_executable(&env._shim.dir().join("plainprog"), "#!/bin/sh\nexec cat\n");
    let (status, v) = phone_body(json!({ "agent_name": "7", "cwd": ws.path, "command": "plainprog" }));
    assert_eq!(status, "200 OK", "{v}");
    assert_eq!(str_of(&v, "agentName"), "7", "{v}");
    assert!(v.get("address").is_none(), "{v}");
    assert_eq!(client_label::mapped(&ws.id, "7"), None);
    // Attach-only under a label with nothing live: today's answer.
    let (status, v) = phone_body(json!({ "agent_name": "9", "cwd": ws.path, "attach_only": true }));
    assert_eq!(status, "404 Not Found", "{v}");
    assert_eq!(v["error"], json!("session_not_live"), "{v}");
}

/// A sidecar wake starts the CLI the sidecar was saved with; with none
/// saved it refuses and starts nothing (never a default CLI).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_with_no_saved_cli_refuses_and_starts_nothing() {
    let env = setup();
    let ws = seed_ws(&env, "lblwake");
    let pane = uuid::Uuid::new_v4().to_string();
    let conv = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::upsert(
            &conn,
            &k2_core::db::schema::WorkspaceTabSession {
                project_id: ws.id.clone(),
                pane_group_id: pane.clone(),
                agent_name: format!("tab-{pane}"),
                session_id: Some(conv.clone()),
                command: None,
                args_json: None,
                cwd: Some(ws.path.clone()),
                last_seen_at: 0,
                pinned_cols: None,
                pinned_rows: None,
                pinned_set_by: None,
            },
        )
        .expect("seed row with no CLI");
        k2_core::workspace_session_handles::allocate_ordinal(&conn, &ws.id, &conv).expect("number");
    }
    let addr = format!("{}/1", ws.handle);
    let r = crate::workspace_msg::deliver_live_with_via(&addr, "hello", "owner", "", true, Duration::from_millis(500), "compose");
    assert!(!r.success, "a wake with no saved CLI must refuse");
    assert_eq!(r.reason.as_deref(), Some("no_agent_mode"), "{:?} {:?}", r.reason, r.hint);
    assert_eq!(sessions_in(&ws), 0, "nothing started");
}

/// An adopted session (daemon restart, k2-ptyd) maps its label again from
/// its meta; a meta without a label, or with a K2 key, maps nothing.
#[test]
fn an_adopted_session_maps_its_label_again() {
    let pid = uuid::Uuid::new_v4().to_string();
    let key = format!("tab-{}", uuid::Uuid::new_v4());
    client_label::note_adopted(&json!({ "client_label": "1", "workspace_uuid": pid }), &key);
    assert_eq!(client_label::mapped(&pid, "1").as_deref(), Some(key.as_str()));
    client_label::note_adopted(&json!({ "client_label": "tab-x", "workspace_uuid": pid }), "tab-y");
    assert_eq!(client_label::mapped(&pid, "tab-x"), None);
    client_label::forget_key(&key);
    assert_eq!(client_label::mapped(&pid, "1"), None, "forgotten with its session");
}

/// The Companion's capability key and the answer's field names.
#[test]
fn the_feature_key_is_advertised() {
    assert_eq!(client_label::FEATURE, "sidecarSpawnAddress");
    assert!(crate::boot_status::features().contains(&"sidecarSpawnAddress"));
    assert_eq!(client_label::META_KEY, "client_label");
}
