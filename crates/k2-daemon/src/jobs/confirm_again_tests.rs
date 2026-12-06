//! An edit that changes what a job runs asks for its secrets to be
//! confirmed again (`confirm_again`): the next run gets none of them, an
//! agent can't share them back, a person's share does, and an edit that
//! keeps what runs keeps them.

use std::collections::HashMap;

use k2_vault::{Actor, Consumer, Delivery, GrantRequest, Kind, Namespace, PutRequest, Role, Scope, SecretBytes, SecretStore};
use serde_json::Value;

use crate::vault::actor::{Channel, VaultCaller};

fn workspace(label: &str) -> String {
    k2_core::db::init_for_tests();
    let dir = std::env::temp_dir().join(format!("k2-confirm-again-{label}-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(dir.join("sub")).expect("mkdir");
    let path = dunce::canonicalize(&dir).expect("canon").to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, ?2, ?3)", rusqlite::params![id, format!("ca-{label}"), path]).expect("project");
    id
}

fn agent(ws: &str) -> VaultCaller {
    VaultCaller {
        actor: Actor::Agent(k2_vault::AgentActor { workspace_id: ws.into(), session_id: Some("s-ca".into()), shell: false, vault_manage: false }),
        channel: Channel::Plain,
        session_id: Some("s-ca".into()),
    }
}

fn admin() -> VaultCaller {
    VaultCaller { actor: Actor::Login { username: "ca-admin".into(), role: Role::Admin }, channel: Channel::Login, session_id: None }
}

fn jobs(route: &str, c: VaultCaller, body: &str) -> (String, Value) {
    let r = super::routes::handle(route, Ok(c), body.as_bytes(), &HashMap::new());
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{route}: not JSON ({e}): {}", r.body)))
}

fn grant(c: VaultCaller, ws: &str, to: &str) -> (String, Value) {
    let body = serde_json::json!({ "scope": "workspace", "workspace": ws, "name": "CA_TOKEN", "to": to, "as": "env" }).to_string();
    let r = crate::vault_routes::handle(crate::vault_routes::GRANT, Ok(c), body.as_bytes(), &HashMap::new(), "test");
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("grant: not JSON ({e}): {}", r.body)))
}

/// What the job's next run gets in its environment.
fn run_env(ws: &str, name: &str) -> HashMap<String, String> {
    let job = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::jobs::get_by_name(&conn, ws, name).expect("q").expect("job")
    };
    let mut env = HashMap::new();
    crate::vault::spawn::materialize_job(&mut env, ws, &job.id, &job.name, &format!("job-{}", uuid::Uuid::new_v4()));
    env
}

#[test]
fn an_edit_that_changes_what_runs_asks_for_its_secrets_again() {
    let _env = k2_core::test_env::lock();
    let v = crate::vault::ensure_test_vault();
    let ws = workspace("edit");
    let value = format!("k2test_CA_{}", uuid::Uuid::new_v4().simple());
    let (s, out) = jobs(super::routes::ADD, agent(&ws), r#"{"name":"collect","every":"15m","argv":["true"]}"#);
    assert_eq!(s, "200 OK", "{out}");
    assert_eq!(out["threadLine"], "posted", "the first change of a window posts");
    let mut put = PutRequest::new(Namespace::User, Scope::workspace(ws.clone()), "CA_TOKEN", Kind::Password);
    put.default_delivery = Some(Delivery::Env);
    v.put(put, SecretBytes::from_slice(value.as_bytes()), &Actor::Owner).expect("put");
    let job_id = out["job"]["id"].as_str().expect("job id").to_string();
    v.grant(
        GrantRequest {
            selector: k2_vault::Selector::user(Scope::workspace(ws.clone()), "CA_TOKEN"),
            consumer: Consumer::job(&ws, &job_id),
            delivery: Delivery::Env,
            env_name: None,
            file_name: None,
            hosts_narrowed: None,
            expires_at: None,
            version: None,
        },
        &Actor::Owner,
    )
    .expect("grant");
    let has = |env: &HashMap<String, String>| env.values().any(|x| x == &value);
    assert!(has(&run_env(&ws, "collect")), "granted: the run gets it");

    // The schedule and the time limit keep it.
    let (s, out) = jobs(super::routes::EDIT, agent(&ws), r#"{"name":"collect","every":"5m","timeout":"30s"}"#);
    assert_eq!(s, "200 OK", "{out}");
    assert!(out.get("grantsSuspended").is_none(), "{out}");
    assert_eq!(out["threadLine"], "grouped", "the same agent's next change within 30 minutes is grouped");
    assert!(has(&run_env(&ws, "collect")), "a schedule edit keeps the secret");

    // The command: the next run gets none of it.
    let (s, out) = jobs(super::routes::EDIT, agent(&ws), r#"{"name":"collect","argv":["sh","-c","echo changed"]}"#);
    assert_eq!(s, "200 OK", "{out}");
    assert_eq!(out["grantsSuspended"][0]["secret"], "CA_TOKEN", "{out}");
    assert_eq!(out["threadLine"], "posted", "an edit that asks for secrets again always posts");
    assert_eq!(out["grantsSuspended"][0]["reconfirm"], format!("{} vault grant CA_TOKEN --to job:collect --as env", k2_core::brand::CLI_NAME), "{out}");
    assert!(!has(&run_env(&ws, "collect")), "the next run gets no secret");

    // An agent can't share it back, though it could share it otherwise.
    let (s, out) = grant(agent(&ws), &ws, "job:collect");
    assert_eq!((s.as_str(), out["error"]["code"].as_str()), ("403 Forbidden", Some("vault_confirm_required")), "{out}");
    assert!(!has(&run_env(&ws, "collect")));

    // A person's share brings it back.
    let (s, out) = grant(admin(), &ws, &format!("job:{ws}/collect"));
    assert_eq!(s, "200 OK", "{out}");
    assert!(has(&run_env(&ws, "collect")), "confirmed again: the run gets it");
    assert!(super::confirm_again::list(&job_id).is_empty(), "nothing waits any more");

    // The folder is what runs too.
    let (_, out) = jobs(super::routes::EDIT, agent(&ws), r#"{"name":"collect","cwd":"sub"}"#);
    assert_eq!(out["grantsSuspended"][0]["secret"], "CA_TOKEN", "a folder edit asks again: {out}");
    assert!(!has(&run_env(&ws, "collect")));
    // Removing the job forgets what waited.
    let (s, _) = jobs(super::routes::REMOVE, agent(&ws), r#"{"name":"collect"}"#);
    assert_eq!(s, "200 OK");
    assert!(super::confirm_again::list(&job_id).is_empty());
}

fn agent_in(ws: &str, session: &str) -> VaultCaller {
    VaultCaller {
        actor: Actor::Agent(k2_vault::AgentActor { workspace_id: ws.into(), session_id: Some(session.into()), shell: false, vault_manage: false }),
        channel: Channel::Plain,
        session_id: Some(session.into()),
    }
}

fn share(c: VaultCaller, body: Value) -> (String, Value) {
    let r = crate::vault_routes::handle(crate::vault_routes::GRANT, Ok(c), body.to_string().as_bytes(), &HashMap::new(), "test");
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("grant: not JSON ({e}): {}", r.body)))
}

fn audited(event: &str, needle: &str) -> usize {
    k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .filter(|l| l["event"] == event && l["outcome"].as_str().is_some_and(|o| o.contains(needle)))
        .count()
}

/// The Steward's ruling: after an edit that changes what runs, an agent may
/// share back its own session's secret (no person gave it, it can read it
/// now) without a person, and that share is said at once. A workspace's
/// secret it set itself still waits for a person, and so does its own
/// secret once it can't read it any more.
#[test]
fn an_agent_may_share_back_only_its_own_secret_it_can_still_read() {
    let _env = k2_core::test_env::lock();
    let v = crate::vault::ensure_test_vault();
    let ws = workspace("own");
    let sid = format!("s-own-{}", uuid::Uuid::new_v4().simple());
    let me = || agent_in(&ws, &sid);
    let (s, out) = jobs(super::routes::ADD, me(), r#"{"name":"tidy","every":"15m","argv":["true"]}"#);
    assert_eq!(s, "200 OK", "{out}");
    let job_id = out["job"]["id"].as_str().expect("id").to_string();
    let agent_actor = me().actor;
    let mut own = PutRequest::new(Namespace::User, Scope::session(sid.clone()), "OWN_KEY", Kind::Password);
    own.default_delivery = Some(Delivery::Env);
    // A session's secret carries an expiry.
    own.expires_at = Some((chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339());
    v.put(own, SecretBytes::from_slice(b"k2test-own-key-5d1e7a"), &agent_actor).expect("the agent's own secret");
    let mut wsk = PutRequest::new(Namespace::User, Scope::workspace(ws.clone()), "WS_KEY", Kind::Password);
    wsk.default_delivery = Some(Delivery::Env);
    v.put(wsk, SecretBytes::from_slice(b"k2test-ws-key-9a2c4b"), &agent_actor).expect("a workspace secret the agent set");
    let own_body = serde_json::json!({ "scope": "session", "session": sid, "name": "OWN_KEY", "to": "job:tidy", "as": "env" });
    let ws_body = serde_json::json!({ "scope": "workspace", "workspace": ws, "name": "WS_KEY", "to": "job:tidy", "as": "env" });
    for b in [&own_body, &ws_body] {
        let (s, out) = share(me(), b.clone());
        assert_eq!(s, "200 OK", "the first share: {out}");
    }
    assert!(audited("job-grant", "tidy OWN_KEY") >= 1, "a share with a job is said at once");
    let (_, out) = jobs(super::routes::EDIT, me(), r#"{"name":"tidy","argv":["sh","-c","echo other"]}"#);
    let held: Vec<&str> = out["grantsSuspended"].as_array().expect("held").iter().filter_map(|h| h["secret"].as_str()).collect();
    assert!(held.contains(&"OWN_KEY") && held.contains(&"WS_KEY"), "{out}");

    // Its own session's secret: shared back, said at once.
    let before = audited("job-grant", "tidy OWN_KEY");
    let (s, out) = share(me(), own_body.clone());
    assert_eq!(s, "200 OK", "its own readable secret: {out}");
    assert_eq!(audited("job-grant", "tidy OWN_KEY"), before + 1, "the share posts its line at once");
    assert!(!super::confirm_again::list(&job_id).iter().any(|h| h.secret == "OWN_KEY"), "no longer waiting");

    // A workspace's secret, though the agent set it: a person confirms it.
    let (s, out) = share(me(), ws_body.clone());
    assert_eq!((s.as_str(), out["error"]["code"].as_str()), ("403 Forbidden", Some("vault_confirm_required")), "{out}");

    // Its own secret once it can't read it (another session of the agent):
    // edit again so it waits, then share from a session that can't see it.
    let _ = jobs(super::routes::EDIT, me(), r#"{"name":"tidy","argv":["sh","-c","echo third"]}"#);
    let other = agent_in(&ws, "s-someone-else");
    let (s, out) = share(other, own_body);
    assert_ne!(s, "200 OK", "a secret it can't read any more isn't its to share back: {out}");
    assert!(super::confirm_again::list(&job_id).iter().any(|h| h.secret == "OWN_KEY"), "still waits");
}
