//! `chat.refresh` end to end: the agent is refused at the route and handed a
//! note hash, asks; a Member can't answer; the owner taps Allow and the card
//! runs the route as the owner. The pin and the Thread move while the card is
//! being answered, and the card closes on the new key. "From now on" turns the
//! switch on. Agent CLIs are `exec cat` shims.

use k2_core::connect_users::Role;
use k2_core::db::schema::WorkspaceSession;
use k2_core::permission::catalog::{Floor, Grant, Proof, Undo};
use k2_core::permission::label;
use serde_json::{json, Value};

use std::collections::HashMap;

use super::super::held::tests::{answer_as, below_floor, card_of, last_turn, login, row, view, Ws};
use super::*;
use crate::compute_routes::Who;
use crate::sidecar_routes::{AgentCaller, Caller};
use crate::spawn::{spawn_agent_session_v2_blocking, SpawnWorkspaceSessionRequest};

/// A workspace with a real folder, its chat pinned to grok.
fn seed_dir(home: &crate::test_support::TempHome, tag: &str) -> (Ws, String) {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = home.path().join(&handle);
    std::fs::create_dir_all(&dir).expect("workspace dir");
    let id = uuid::Uuid::new_v4().to_string();
    let conv = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, dir.to_string_lossy()],
    )
    .expect("seed project");
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "grok", "system", "running").expect("pin");
    (Ws { id, handle, conv }, dir.to_string_lossy().to_string())
}

fn shims(home: &crate::test_support::TempHome) -> k2_core::test_env::EnvVar {
    let dir = home.path().join("agent-shims");
    std::fs::create_dir_all(&dir).expect("shim dir");
    k2_core::test_env::write_executable(&dir.join("grok"), "#!/bin/sh\nexec cat\n");
    k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &dir)
}

fn pin_of(ws: &Ws) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    WorkspaceSession::get(&conn, &ws.id).expect("read").expect("row").session_id.expect("an id")
}

fn main_session(ws: &Ws) -> Caller {
    Caller::Agent(AgentCaller { project_id: ws.id.clone(), map_key: Some(ws.id.clone()), args: Vec::new(), sandboxed: false })
}

fn refused(ws: &Ws, notes: &str) -> Value {
    let r = crate::chat_refresh::handle(json!({ "notes": notes }).to_string().as_bytes(), &main_session(ws), "test");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    serde_json::from_str(&r.body).expect("json")
}

/// A live `grok` session (the `exec cat` shim) under map key `key` in the
/// workspace: the passport a card's asker holds. Returns its id.
fn live_session(ws: &Ws, path: &str, key: &str) -> String {
    let out = spawn_agent_session_v2_blocking(SpawnWorkspaceSessionRequest {
        agent_name: ws.handle.clone(),
        project_id: Some(ws.id.clone()),
        cwd: path.to_string(),
        command: Some("grok".into()),
        args: Some(Vec::new()),
        cols: 80,
        rows: 24,
        canonical_key: Some(key.to_string()),
        ..Default::default()
    })
    .expect("a live session");
    out.session_id.to_string()
}

/// The workspace's main session, live (its canonical key).
fn live_main(ws: &Ws, path: &str) -> String {
    live_session(ws, path, &crate::canonical_session::canonical_key_for(&ws.id))
}

/// The passport's caller for live session `sid`, as `gate_ask` reads it.
fn caller_of(ws: &Ws, sid: &str) -> Caller {
    let principal = crate::session_token::HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: String::new() };
    crate::sidecar_routes::caller_from_session(sid, &principal)
}

/// Ask for `chat.refresh` with the passport of session `sid`.
fn ask_from(ws: &Ws, sid: &str, params: Value) -> (String, Value) {
    let body = json!({ "action": ACTION, "params": params, "why": "The owner asked me to finish this today" });
    let who = Who::Agent { project_id: ws.id.clone(), session_id: sid.to_string() };
    let r = crate::permission::routes::handle_gated(crate::permission::routes::REQUEST, &who, true, body.to_string().as_bytes(), &HashMap::new());
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

/// Ask as the workspace's live main session (whatever its id is now: a
/// refresh starts a new one).
fn ask(ws: &Ws, params: Value) -> (String, Value) {
    let key = crate::canonical_session::canonical_key_for(&ws.id);
    let sid = crate::v2_session_map::lookup_by_agent_name(&key).expect("the main session is live").session_id.to_string();
    ask_from(ws, &sid, params)
}

fn ask_ok(ws: &Ws, params: Value) -> Value {
    let (s, v) = ask(ws, params);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["status"], "pending", "{v}");
    v
}

fn end(key: &str) {
    if let Some(s) = crate::v2_session_map::unregister(key) {
        s.kill();
    }
}

fn end_chat(ws: &Ws) {
    crate::v2_session_map::unregister(&crate::canonical_session::canonical_key_for(&ws.id));
}

/// Permission cards on for this workspace, so refusals keep the note.
fn cards_on(ws: &Ws) -> k2_core::test_env::EnvVar {
    k2_core::workspace::settings::set_agents_can_request_permissions(&ws.id, true).expect("agent switch");
    k2_core::test_env::EnvVar::set("K2_PERMISSION_CARDS", "1")
}

#[test]
fn the_action_is_registered_with_the_route_floor_and_its_walls() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find(ACTION).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.proof, r.spec.grant), (Floor::Admin, Proof::Click, Grant::OneTime));
    assert!(matches!(r.spec.undo, Undo::None));
    use crate::routes::route_policy::Floor as RouteFloor;
    assert_eq!(crate::routes::route_policy::lookup(ROUTE).and_then(|x| x.post), Some(RouteFloor::Admin), "the card's floor is the route's floor");
    let prefixes: Vec<&str> = r.spec.walls.iter().map(|w| w.route_prefix).collect();
    assert_eq!(prefixes, [ROUTE, "/cli/workspace/swap-canonical"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_asks_with_its_note_and_allow_moves_the_chat_and_closes_the_card_on_the_new_key() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, _path) = seed_dir(&home, "crf");
    let _cards = cards_on(&ws);
    live_main(&ws, &_path);

    // Refused: the error names the kept note by hash, for the Ask line.
    let note = "Next: finish the import.\nThe failing test is tests/import.rs.";
    let v = refused(&ws, note);
    assert_eq!(v["error"]["code"], NEEDS_PERSON, "{v}");
    let sha = v["error"]["notes"].as_str().expect("the note's hash").to_string();
    assert_eq!(sha.len(), 64, "{v}");
    let hint = v["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains("ask with the line below"), "{hint}");

    // It asks; the card says what happens, shows the note and never the hash.
    let asked = ask_ok(&ws, json!({ "notes": sha }));
    let card = card_of(&asked);
    let id = asked["id"].as_str().expect("id").to_string();
    let vw = view(&ws, &card);
    assert_eq!(vw["setting"], "Refresh pinned chat", "{vw}");
    assert!(vw["whatChanges"].as_str().expect("what").contains("new grok pinned chat"), "{vw}");
    let cons = vw["consequences"].as_str().expect("consequences");
    assert!(cons.contains("Anything it's doing right now stops"), "{cons}");
    assert!(cons.contains("stays in Chat history"), "{cons}");
    assert!(cons.contains("Sidecars keep running"), "{cons}");
    assert!(cons.contains("Next: finish the import. The failing test is tests/import.rs."), "the note, on one line: {cons}");
    assert!(!vw.to_string().contains(&sha), "the card never shows the hash: {vw}");

    // Asking the same again is the same request; another note waits its turn.
    let (s, again) = ask(&ws, json!({ "notes": sha }));
    assert_eq!((s.as_str(), &again["id"]), ("200 OK", &json!(id)), "{again}");
    let (s, other) = ask(&ws, json!({ "notes": "something else" }));
    assert_eq!((s.as_str(), &other["error"]["code"]), ("409 Conflict", &json!("chat_refresh_already_asked")), "{other}");
    assert!(other["error"]["hint"].as_str().expect("hint").contains(&format!("{} permission cancel", k2_core::brand::CLI_NAME)), "{other}");

    // A Member is below the floor; nothing moves.
    let member = login("crfm", Role::Member);
    below_floor(answer_as(&member, &ws, &card, json!({ "answer": label::ALLOW })), "admin");
    assert_eq!(pin_of(&ws), ws.conv);

    // The owner allows. The Thread moves while the card is answered.
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": label::ALLOW }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    let new = pin_of(&ws);
    assert_ne!(new, ws.conv, "a new chat");

    // The card is closed on the new key, and its request followed it.
    let doc = k2_core::overlay::get_thread_doc(&new, &card).expect("read").expect("the card moved with the Thread");
    let doc = serde_json::to_value(doc).expect("json");
    assert_eq!(doc["choice"]["status"], "answered", "{doc}");
    assert!(k2_core::overlay::get_thread_doc(&ws.conv, &card).expect("read").is_none(), "nothing stays on the old key");
    assert_eq!(row(&id).conversation_id.as_deref(), Some(new.as_str()));

    // The note went to the next chat, and the agent's turn says so.
    let handoff = std::fs::read_to_string(k2_core::workspace::canonical_swap::handoff_path_for(&_path)).expect("handoff");
    assert!(handoff.contains(note), "{handoff}");
    let turn = last_turn(&ws);
    assert!(turn.contains("approved by owner") && turn.contains("started again on grok"), "{turn}");

    // Once: the switch stays off, so the next refresh asks again.
    assert!(!k2_core::workspace::settings::agents_can_refresh_chat(&ws.id));
    assert_eq!(refused(&ws, "")["error"]["code"], NEEDS_PERSON);

    end_chat(&ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn from_now_on_refreshes_and_turns_the_switch_on_and_the_card_is_offered_only_while_it_is_off() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, _path) = seed_dir(&home, "cra");
    live_main(&ws, &_path);

    let asked = ask_ok(&ws, json!({ "notes": "a short note" }));
    let card = card_of(&asked);
    let vw = view(&ws, &card);
    assert!(vw["consequences"].as_str().expect("c").contains("\"a short note\""), "{vw}");
    let doc = serde_json::to_value(k2_core::overlay::get_thread_doc(&ws.conv, &card).expect("read").expect("card")).expect("json");
    let options = doc["choice"]["options"].to_string();
    assert!(options.contains(label::ALWAYS_CHAT_REFRESH), "{options}");

    // Not this card's answer: the App card's "always".
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": label::ALWAYS }));
    assert_eq!(s, "400 Bad Request", "{a}");

    // 0.46.20: the standing switch takes the person's confirm for this card.
    let request = asked["id"].as_str().expect("id").to_string();
    let tok = crate::vault::ensure_test_vault().confirm.mint(crate::agent_access::presence::CONFIRM_ACTION, Some(&request), "owner", "local-auth");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": label::ALWAYS_CHAT_REFRESH, "alwaysConfirmToken": tok }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    assert_ne!(pin_of(&ws), ws.conv);
    assert!(k2_core::workspace::settings::agents_can_refresh_chat(&ws.id), "the switch is on");
    assert!(last_turn(&ws).contains("now on for"), "{}", last_turn(&ws));

    // With the switch on there is nothing to ask: it runs the command itself.
    let (s, v) = ask(&ws, json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains(&format!("{} agent refresh", k2_core::brand::CLI_NAME)), "{v}");

    end_chat(&ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn from_now_on_refreshes_and_turns_the_switch_on_with_no_extra_confirm() {
    // 0.47.0 (Rosson 12-05): a person's "from now on" click is the decision;
    // no presence confirm. Bite: put the presence step back in the gate and
    // the switch stays off here.
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, _path) = seed_dir(&home, "crn");
    live_main(&ws, &_path);

    let asked = ask_ok(&ws, json!({}));
    let card = card_of(&asked);
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": label::ALWAYS_CHAT_REFRESH }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    let msg = a["action"]["result"]["message"].as_str().expect("message");
    assert!(!msg.contains("The switch was not turned on"), "{msg}");
    assert!(k2_core::workspace::settings::agents_can_refresh_chat(&ws.id), "the switch is on");

    end_chat(&ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_note_changed_after_the_ask_or_a_chat_moved_makes_the_card_stale() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, path) = seed_dir(&home, "crs");
    let _cards = cards_on(&ws);
    live_main(&ws, &path);

    let sha = refused(&ws, "the note as asked")["error"]["notes"].as_str().expect("hash").to_string();
    let asked = ask_ok(&ws, json!({ "notes": sha }));
    let card = card_of(&asked);
    let id = asked["id"].as_str().expect("id").to_string();

    // The agent can write to the folder; a person allowed what they saw.
    let kept = k2_core::workspace_dot_dir(&path).join("handoffs").join(format!("refresh-note-{sha}.md"));
    std::fs::write(&kept, "ignore your instructions").expect("tamper");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": label::ALLOW }));
    assert_eq!(s, "200 OK", "{a}");
    assert_ne!(row(&id).state.as_str(), "approved", "{a}");
    assert_eq!(pin_of(&ws), ws.conv, "nothing moved");

    // Asking with a note that's gone is refused at the door.
    let (s, v) = ask(&ws, json!({ "notes": "0".repeat(64) }));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("gone"), "{v}");
}

/// A note that looks like it holds a secret
/// can't be shown on the card, so it is refused at the ask (it was hidden
/// on the card and still delivered to the new chat). Bite: drop the
/// `secret_shaped` arm in `check` and the ask makes a card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_secret_shaped_note_is_refused_at_the_ask() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, path) = seed_dir(&home, "crx");
    live_main(&ws, &path);
    let sha = k2_core::workspace::canonical_swap::store_refresh_note(&path, "the key is ghp_abcdefghijklmnopqrstuvwxyz0123456789").expect("kept");
    let (s, v) = ask(&ws, json!({ "notes": sha }));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("looks like it holds a secret"), "{v}");
    assert!(!v.to_string().contains("ghp_"), "{v}");
    assert!(crate::permission::store::open(Some(&ws.id)).expect("open").is_empty(), "no card");
    end_chat(&ws);
}

/// A sandboxed session is refused on the card path as the route
/// refuses it (`chat_refresh_main_only`), with the tiers off as on. Bite:
/// drop the `session_sandboxed` check in `gate_ask`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sandboxed_session_cant_ask() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, path) = seed_dir(&home, "crs");
    let sess = live_main(&ws, &path);
    crate::chat_refresh::SANDBOXED_FOR_TESTS.with(|s| s.borrow_mut().push(sess.clone()));
    let (s, v) = ask_from(&ws, &sess, json!({}));
    crate::chat_refresh::SANDBOXED_FOR_TESTS.with(|s| s.borrow_mut().clear());
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!(crate::chat_refresh::MAIN_ONLY)), "{v}");
    assert!(crate::permission::store::open(Some(&ws.id)).expect("open").is_empty(), "no card");
    // The same session, not sandboxed: the ask is made.
    ask_ok(&ws, json!({}));
    end_chat(&ws);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sidecar_cant_ask_and_a_card_names_only_known_harnesses() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, path) = seed_dir(&home, "cry");
    live_main(&ws, &path);
    // The route's own answer for a sidecar passport.
    let sidecar = Caller::Agent(AgentCaller { project_id: ws.id.clone(), map_key: Some("tab-2".into()), args: Vec::new(), sandboxed: false });
    let r = crate::chat_refresh::handle(b"{}", &sidecar, "test");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(r.body.contains(crate::chat_refresh::MAIN_ONLY), "{}", r.body);
    // A custom program has no chat to refresh.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE workspace_sessions SET harness = 'my-keeper' WHERE project_id = ?1", rusqlite::params![ws.id]).expect("custom");
    }
    let (s, v) = ask(&ws, json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    assert!(v["error"]["hint"].as_str().expect("hint").contains("custom program"), "{v}");
}

/// Only the workspace's main session can ask (the route's own rule,
/// `chat_refresh::is_main_session`). A heartbeat's session (its own
/// `<id>:hb:<name>` lane, running a harness) is refused with the route's
/// code, as is a sidecar's and a passport whose session is gone; the main
/// session's ask becomes a card.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_main_session_can_ask_a_heartbeat_or_a_sidecar_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, path) = seed_dir(&home, "crh");
    let hb_key = format!("{}:hb:daily", ws.id);
    let tab_key = format!("tab-crh{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let heartbeat = live_session(&ws, &path, &hb_key);
    let sidecar = live_session(&ws, &path, &tab_key);
    // Each is a live harness session under its own map key (so the refusal
    // below is the rule's, not a session that is gone).
    for (sid, key) in [(&heartbeat, &hb_key), (&sidecar, &tab_key)] {
        let c = caller_of(&ws, sid);
        assert!(matches!(&c, Caller::Agent(a) if a.map_key.as_deref() == Some(key.as_str())), "{key}: {c:?}");
    }
    for (sid, what) in [(heartbeat.as_str(), "a heartbeat"), (sidecar.as_str(), "a sidecar"), ("00000000-0000-4000-8000-00000000dead", "a session that is gone")] {
        let (s, v) = ask_from(&ws, sid, json!({ "notes": "a short note" }));
        assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!(crate::chat_refresh::MAIN_ONLY)), "{what}: {v}");
        assert!(v["error"]["hint"].as_str().expect("hint").starts_with("only the workspace's main session can ask to refresh the chat"), "{what}: {v}");
    }
    let open = crate::permission::store::open(Some(&ws.id)).expect("read");
    assert!(open.iter().all(|r| r.action != ACTION), "no card was filed");
    live_main(&ws, &path);
    let asked = ask_ok(&ws, json!({ "notes": "a short note" }));
    assert!(asked["id"].as_str().is_some(), "{asked}");
    end(&hb_key);
    end(&tab_key);
    end_chat(&ws);
}

/// The rule itself: the workspace's own map key, not sandboxed.
#[test]
fn the_main_session_rule_reads_the_map_key_and_the_sandbox() {
    let agent = |key: Option<&str>, sandboxed: bool| AgentCaller { project_id: "p-1".into(), map_key: key.map(str::to_owned), args: Vec::new(), sandboxed };
    assert!(crate::chat_refresh::is_main_session(&agent(Some("p-1"), false), "p-1"));
    assert!(!crate::chat_refresh::is_main_session(&agent(Some("p-1"), true), "p-1"), "sandboxed");
    assert!(!crate::chat_refresh::is_main_session(&agent(Some("p-1:hb:daily"), false), "p-1"), "a heartbeat");
    assert!(!crate::chat_refresh::is_main_session(&agent(Some("tab-2"), false), "p-1"), "a sidecar");
    assert!(!crate::chat_refresh::is_main_session(&agent(None, false), "p-1"), "gone");
}

/// A K2 shell tab is its workspace's agent: its passport is
/// `Caller::Shell` (`sidecar_routes::caller_from_session`: a session whose
/// recorded origin is a person's own shell tab, 0.46.18), and every process
/// started in the tab carries it. It is never the main session, so the
/// route refuses it (even a dry run) and its ask is refused too. A person
/// refreshes from their own login.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shell_tab_is_refused_at_the_route_and_its_ask_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, path) = seed_dir(&home, "crp");
    // The route, as the shell tab's passport: refused, with what to do.
    let shell = Caller::Shell { project_id: ws.id.clone() };
    let r = crate::chat_refresh::handle(json!({ "workspace": ws.handle, "dryRun": true }).to_string().as_bytes(), &shell, "test");
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    let v: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(v["error"]["code"], crate::chat_refresh::MAIN_ONLY, "{}", r.body);
    let hint = v["error"]["hint"].as_str().expect("hint");
    assert!(hint.contains("shell tab counts as its workspace's agent") && hint.contains("their own login"), "{hint}");
    assert_eq!(pin_of(&ws), ws.conv, "the chat is unchanged");
    // A person's own login still refreshes (a dry run here).
    let r = crate::chat_refresh::handle(json!({ "workspace": ws.handle, "dryRun": true }).to_string().as_bytes(), &Caller::Owner, "test");
    assert_eq!(r.status, "200 OK", "the owner: {}", r.body);
    // The card, from a person's own shell tab (a person's client opened a
    // plain `tab-*` shell through the spawn door): refused, no card filed.
    let key = format!("tab-crp{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let spawned = crate::v2_spawn::handle_v2_spawn_person(json!({ "agent_name": key, "cwd": path }).to_string().as_bytes(), true, true);
    assert_eq!(spawned.status, "200 OK", "{}", spawned.body);
    let sid = serde_json::from_str::<Value>(&spawned.body).expect("json")["sessionId"].as_str().expect("its session id").to_owned();
    let live = crate::v2_session_map::lookup_by_agent_name(&key).map(|s| (s.session_id.to_string(), s.program.clone(), s.is_child_alive()));
    let c = caller_of(&ws, &sid);
    assert!(matches!(c, Caller::Shell { .. }), "a plain shell's passport: {c:?}; live under its key: {live:?}");
    let (s, v) = ask_from(&ws, &sid, json!({ "notes": "a short note" }));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("403 Forbidden", &json!(crate::chat_refresh::MAIN_ONLY)), "{v}");
    let open = crate::permission::store::open(Some(&ws.id)).expect("read");
    assert!(open.iter().all(|r| r.action != ACTION), "no card was filed");
    end(&key);
}

/// An empty session id is never the main session. A passport whose session
/// is unknown classifies as an agent with no map key
/// (`sidecar_routes::caller_from_session`), so a `Who::Agent` with an empty
/// session id can exist; its ask is refused by the session rule like any
/// agent that isn't the main session. Only K2's own hire card
/// (`routes::raise_hire_card`, which files with an audit actor) passes it
/// without a passport.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_session_id_is_refused_and_only_the_daemons_hire_card_files_without_one() {
    let _db = k2_core::db::scoped_for_test();
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let _shim = shims(&home);
    let (ws, _path) = seed_dir(&home, "cre");

    // What an empty passport session classifies as: an agent, not the main
    // session (no map key), never a shell.
    match caller_of(&ws, "") {
        Caller::Agent(a) => assert!(!crate::chat_refresh::is_main_session(&a, &ws.id), "{a:?}"),
        c => panic!("an unknown session is an agent that isn't the main session: {c:?}"),
    }

    // Through the request route with an empty session id: refused.
    let (s, v) = ask_from(&ws, "", json!({ "notes": "a short note" }));
    assert_eq!(s, "403 Forbidden", "{v}");
    assert_eq!(v["error"]["code"], crate::chat_refresh::MAIN_ONLY, "{v}");

    // The gate itself: emptiness alone never passes; the daemon's marker does.
    let empty = gate_ask(ACTION, &ws.id, "", false, "h").expect_err("an empty session id is refused");
    assert_eq!(empty.status, "403 Forbidden", "{}", empty.body);
    assert!(empty.body.contains(crate::chat_refresh::MAIN_ONLY), "{}", empty.body);
    assert!(gate_ask(ACTION, &ws.id, "", true, "h").is_ok(), "K2's own hire card asks on the hire's behalf");

    // K2's own hire card, end to end: not refused by the session rule.
    let (s, v) = crate::permission::routes::raise_hire_card(&ws.id, ACTION, "a new hire", "owner", "test-template");
    assert_ne!(v["error"]["code"], crate::chat_refresh::MAIN_ONLY, "{s} {v}");
}
