//! Plan 4b v6 routes: who may accept and "Ask again", the audit lines, and
//! the record gone after "Ask again". A temp home and a per-thread
//! database; callers built as the dispatcher's classifier builds them.

use super::*;
use crate::sidecar_routes::AgentCaller;
use k2_core::connect_users::Role;

struct Env {
    _db: k2_core::db::TestDbGuard,
    _home: crate::test_support::TempHome,
}

fn env() -> Env {
    let home = crate::test_support::TempHome::new();
    let db = k2_core::db::scoped_for_test();
    Env { _db: db, _home: home }
}

/// A registered workspace, its folder under the temp home: (id, handle).
fn workspace(e: &Env, tag: &str) -> (String, String) {
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &id[..8]);
    let dir = e._home.path().join(&handle);
    std::fs::create_dir_all(&dir).expect("workspace dir");
    let path = dunce::canonicalize(&dir).expect("canonical").to_string_lossy().into_owned();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle, default_agent) VALUES (?1, ?2, ?3, ?2, 'claude')",
        rusqlite::params![id, handle, path],
    )
    .expect("project");
    (id, handle)
}

fn login(name: &str, role: Role) -> Caller {
    k2_core::connect_users::add_user(name, "password123").expect("add");
    if role != Role::Member {
        k2_core::connect_users::set_role(name, role).expect("role");
    }
    Caller::Login { username: name.to_string() }
}

fn call(path: &str, caller: &Caller, handle: &str) -> (String, Value) {
    let body = json!({ "workspace": handle }).to_string();
    let is_post = path != STATE_PATH;
    let params: HashMap<String, String> = if is_post { HashMap::new() } else { [("workspace".to_string(), handle.to_string())].into() };
    let r = handle_req(is_post, path, caller, if is_post { body.as_bytes() } else { &b""[..] }, &params);
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn handle_req(is_post: bool, path: &str, caller: &Caller, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    handle(is_post, path, caller, body, params, "test")
}

fn lines(handle: &str) -> Vec<Value> {
    k2_core::auth_audit::tail(1000)
        .expect("audit")
        .into_iter()
        .filter(|e| e["event"] == AUDIT_EVENT && e["outcome"].as_str().is_some_and(|o| o.contains(handle) || o.starts_with("refused:")))
        .collect()
}

fn agent(project_id: &str) -> Caller {
    Caller::Agent(AgentCaller { project_id: project_id.to_string(), map_key: Some(project_id.to_string()), args: Vec::new(), sandboxed: false })
}

#[test]
fn the_owner_and_an_admin_accept_and_ask_again_and_each_change_is_audited() {
    let e = env();
    let (id, handle) = workspace(&e, "bpo");
    let (s, v) = call(STATE_PATH, &Caller::Owner, &handle);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!((v["accepted"].clone(), v["applies"].clone(), v["canDecide"].clone()), (json!(false), json!(true), json!(true)), "{v}");
    assert_eq!(v["tool"], "claude");

    let (s, v) = call(ACCEPT_PATH, &Caller::Owner, &handle);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["accepted"], true, "{v}");
    assert!(v["by"].as_str().is_some_and(|b| !b.is_empty()), "{v}");
    assert!(v["at"].as_i64().is_some_and(|t| t > 0), "{v}");
    assert!(bypass_consent::read(&id).unwrap().is_some());

    let admin = login("bpadmin", Role::Admin);
    let (s, v) = call(ASK_AGAIN_PATH, &admin, &handle);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["accepted"], false, "{v}");
    assert!(bypass_consent::read(&id).unwrap().is_none(), "the record is gone after Ask again");
    let mut args = vec!["--dangerously-skip-permissions".to_string()];
    assert!(!bypass_consent::apply_to_spawn(Some(&id), Some("claude"), &mut args), "the next spawn has no option");

    let (s, v) = call(ACCEPT_PATH, &admin, &handle);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["by"], "bpadmin", "{v}");
    let (_, v) = call(STATE_PATH, &admin, &handle);
    assert_eq!((v["accepted"].clone(), v["by"].clone()), (json!(true), json!("bpadmin")), "the state reads it back: {v}");

    let got: Vec<(String, String)> = lines(&handle)
        .iter()
        .filter(|e| e["outcome"].as_str().is_some_and(|o| o.contains(&handle)))
        .map(|e| (e["user"].as_str().unwrap_or_default().to_string(), e["outcome"].as_str().unwrap_or_default().to_string()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("owner".to_string(), format!("accepted {handle}")),
            ("login:bpadmin".to_string(), format!("removed {handle}")),
            ("login:bpadmin".to_string(), format!("accepted {handle}")),
        ],
        "one bypass-consent line per change: who and the workspace"
    );
}

#[test]
fn a_member_reads_but_never_changes_it() {
    let e = env();
    let (id, handle) = workspace(&e, "bpm");
    let member = login("bpmember", Role::Member);
    let (s, v) = call(STATE_PATH, &member, &handle);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["canDecide"], false, "{v}");
    for path in [ACCEPT_PATH, ASK_AGAIN_PATH] {
        let (s, v) = call(path, &member, &handle);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("admin_only")), "{path}: {v}");
    }
    assert!(bypass_consent::read(&id).unwrap().is_none());
    assert!(lines(&handle).iter().any(|e| e["user"] == "login:bpmember" && e["outcome"] == "refused:admin_only accept"), "the refusal is audited");
}

#[test]
fn passports_agents_and_api_keys_are_refused() {
    let e = env();
    let (id, handle) = workspace(&e, "bpp");
    bypass_consent::accept(&id, "rosita").expect("accept");
    for (caller, code) in [
        (agent(&id), "wrong_credential"),
        (Caller::Shell { project_id: id.clone() }, "wrong_credential"),
        (Caller::WrongCredential, "wrong_credential"),
        (Caller::Invalid, "invalid_token"),
    ] {
        for path in [STATE_PATH, ACCEPT_PATH, ASK_AGAIN_PATH] {
            let (s, v) = call(path, &caller, &handle);
            assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some(code)), "{caller:?} {path}: {v}");
        }
    }
    assert!(bypass_consent::read(&id).unwrap().is_some(), "an agent never removed its own accept");
    // None of them is an agent verb: a passport never reaches the handler.
    for p in [STATE_PATH, ACCEPT_PATH, ASK_AGAIN_PATH] {
        assert!(!crate::session_token::is_agent_verb(p), "{p}");
    }
}

/// The admin agent is an agent: refused on the read and both writes, as
/// any agent is, and its refused writes are audited. The accept stands.
#[test]
fn an_admin_agent_is_refused_on_the_read_and_the_writes() {
    let e = env();
    let (id, handle) = workspace(&e, "bpaa");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let admin = Caller::AdminAgent(crate::admin_agent::AdminAgentCaller::for_tests(&id, "s-admin"));
    for path in [STATE_PATH, ACCEPT_PATH, ASK_AGAIN_PATH] {
        let (s, v) = call(path, &admin, &handle);
        assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("wrong_credential")), "{path}: {v}");
        assert!(v.get("accepted").is_none() && v.get("by").is_none(), "nothing of the accept: {v}");
    }
    assert_eq!(bypass_consent::read(&id).unwrap().map(|r| r.by), Some("rosita".to_string()), "unchanged");
    assert!(
        lines(&handle).iter().any(|e| e["user"].as_str().is_some_and(|u| u.starts_with("admin-agent:")) && e["outcome"] == "refused:wrong_credential ask-again"),
        "the refused write is audited as the admin agent"
    );
}

#[test]
fn the_writes_are_post_only_and_need_a_workspace() {
    let e = env();
    let (_id, handle) = workspace(&e, "bpu");
    let r = handle_req(false, ACCEPT_PATH, &Caller::Owner, b"", &HashMap::new());
    assert_eq!(r.status, "405 Method Not Allowed");
    let r = handle_req(true, STATE_PATH, &Caller::Owner, b"{}", &HashMap::new());
    assert_eq!(r.status, "405 Method Not Allowed");
    let r = handle_req(true, ACCEPT_PATH, &Caller::Owner, b"{}", &HashMap::new());
    assert_eq!(r.status, "400 Bad Request", "{}", r.body);
    let (s, v) = call(ACCEPT_PATH, &Caller::Owner, "no-such-workspace");
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("404 Not Found", Some("workspace_not_found")), "{v}");
    let _ = handle;
}

/// Who may read a workspace's who-accepted line: the logins that see the
/// workspace. K2 has no per-workspace rule for logins (a Member and above
/// reaches every workspace), so the one login that can't see it is a Voice
/// & Chat only one: refused by the route's Member floor and again here,
/// and its body says nothing of the accept.
#[test]
fn a_login_that_cant_see_the_workspace_never_reads_who_accepted() {
    let e = env();
    let (id, handle) = workspace(&e, "bpv");
    bypass_consent::accept(&id, "rosita").expect("accept");
    let voice = login("bpvoice", Role::VoiceChat);
    let (s, v) = call(STATE_PATH, &voice, &handle);
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("role_required")), "{v}");
    let body = v.to_string();
    assert!(!body.contains("rosita") && v.get("accepted").is_none() && v.get("by").is_none(), "nothing of the accept: {v}");
    for path in [ACCEPT_PATH, ASK_AGAIN_PATH] {
        let (s, _) = call(path, &voice, &handle);
        assert_eq!(s, "403 Forbidden", "{path}");
    }
    assert_eq!(bypass_consent::read(&id).unwrap().map(|r| r.by), Some("rosita".to_string()), "unchanged");
    // The route's floor refuses that login before the handler, too.
    let row = crate::routes::route_policy::lookup(STATE_PATH).expect("classified");
    assert_eq!(row.get, Some(crate::routes::route_policy::Floor::Member));
    assert!(!crate::routes::route_policy::Floor::Member.admits(Role::VoiceChat));
    // A login that is gone reads nothing either.
    let gone = Caller::Login { username: "bpgone".into() };
    let (s, v) = call(STATE_PATH, &gone, &handle);
    assert_eq!((s.as_str(), v["error"]["code"].as_str()), ("403 Forbidden", Some("role_required")), "{v}");
}
