//! B-7: `POST /cli/agent-principal/set`. T-AG-12c (SB-7): a shell-tab
//! passport, an agent started in that tab and an agent passport are each
//! refused, with no principal written and no audit line of a change. The
//! owner token takes this computer's own user check (the presence module's
//! test seam: no real prompt).

use serde_json::{json, Value};

use super::*;
use crate::sidecar_routes::AgentCaller;
use crate::vault_routes::presence::{self, fake as seam};
use k2_core::connect_users::Role;

/// This computer's owner check for the test thread, cleared on drop.
struct Presence;

impl Presence {
    fn offers(method: Option<&'static str>, approve: bool) -> Self {
        seam::set(Some(seam::Fake { method, approve }));
        Presence
    }
    /// The person at this computer approves its prompt.
    #[allow(dead_code)]
    fn approving() -> Self {
        Self::offers(Some(presence::LOCAL_AUTH), true)
    }
}

impl Drop for Presence {
    fn drop(&mut self) {
        seam::set(None);
    }
}

const WS: &str = "5e2c9a10-0000-4000-8000-00000000b007";

fn add_workspace() {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path) VALUES (?1, 'sales', '/tmp/k2-b7-sales')", [WS]).expect("a workspace");
}

fn login(name: &str, role: Role) -> Caller {
    k2_core::connect_users::add_user(name, "a password 12345").expect("add the login");
    k2_core::connect_users::set_role(name, role).expect("its role");
    Caller::Login { username: name.to_string() }
}

fn id_of(name: &str) -> String {
    k2_core::connect_users::user_uuid(name).expect("read").expect("an id")
}

fn post(caller: Caller, body: Value) -> (u16, Value) {
    parse(&handle(caller, true, body.to_string().as_bytes(), "test"))
}

fn parse(r: &CliResponse) -> (u16, Value) {
    let code: u16 = r.status.split(' ').next().and_then(|c| c.parse().ok()).unwrap_or_else(|| panic!("status line {}", r.status));
    let v: Value = serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body));
    (code, v)
}

fn code_of(v: &Value) -> &str {
    v.pointer("/error/code").and_then(Value::as_str).unwrap_or_else(|| panic!("no error code: {v}"))
}

/// `(principal_login, principal_set_by, principal_set_at)` of the workspace.
fn stored() -> (Option<String>, Option<String>, Option<i64>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT principal_login, principal_set_by, principal_set_at FROM projects WHERE id = ?1", [WS], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
    })
    .expect("the workspace row")
}

/// `(user, outcome)` of every `agent-principal-set` line.
fn audit_lines() -> Vec<(String, String)> {
    k2_core::auth_audit::read_all()
        .expect("the audit log")
        .into_iter()
        .filter(|l| l["event"] == AUDIT_EVENT)
        .map(|l| (l["user"].as_str().expect("user").to_string(), l["outcome"].as_str().expect("outcome").to_string()))
        .collect()
}

/// T-AG-12c (SB-7): a shell tab's passport (K2's `admin_human` counts it
/// as an Admin), an agent started in that tab (it carries the same
/// passport, so it is the same caller), an agent's passport, an App pass or
/// API key, and a Member login are each refused. Nothing is written and no
/// audit line records a change; each refusal is on the audit log as one.
/// The route is not an agent verb, so a passport over TCP never classifies
/// as a person.
#[test]
fn t_ag_12c_passports_shell_tabs_and_members_are_refused() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspace();
    login("alex", Role::Member);
    let member = Caller::Login { username: "alex".into() };
    let shell_tab = Caller::Shell { project_id: WS.into() };
    let agent_in_the_tab = Caller::Shell { project_id: WS.into() };
    let agent = Caller::Agent(AgentCaller { project_id: WS.into(), map_key: Some("tab-1".into()), args: Vec::new(), sandboxed: false });
    let cases = [
        ("a shell tab", shell_tab, 403, "forbidden"),
        ("an agent started in that shell tab", agent_in_the_tab, 403, "forbidden"),
        ("an agent's passport", agent, 403, "forbidden"),
        ("an App pass or API key", Caller::WrongCredential, 403, "wrong_credential"),
        ("a Member login", member, 403, "forbidden"),
        ("no credential", Caller::Invalid, 401, "unauthorized"),
    ];
    for (what, caller, status, code) in cases {
        for principal in [json!("alex"), Value::Null] {
            let (s, v) = post(caller.clone(), json!({ "workspace": WS, "principal": principal }));
            assert_eq!((s, code_of(&v)), (status, code), "{what}: {v}");
        }
        assert_eq!(stored(), (None, None, None), "{what}: no principal written");
    }
    let lines = audit_lines();
    assert!(lines.iter().all(|(_, o)| o.starts_with("refused: ")), "no audit line of a change: {lines:?}");
    assert_eq!(lines.len(), 10, "each refusal with a credential is audited: {lines:?}");
    assert!(lines.iter().any(|(u, _)| u.starts_with("shell:")), "{lines:?}");
    assert!(lines.iter().any(|(u, _)| u.starts_with("agent:")), "{lines:?}");
    assert!(!crate::session_token::is_agent_verb(ROUTE), "a passport over TCP reads as a wrong credential here");
    assert!(
        matches!(crate::sidecar_routes::caller_from_tcp(ROUTE, "token=not-a-session.secret", None, "the-owner"), Caller::Invalid | Caller::WrongCredential),
        "a passport-shaped token is never a person on this route"
    );
}

/// An Admin login sets the principal: the login's **id** is stored (not
/// the username), with who set it (`login:<id>`) and when, and one audit
/// line records the change. The owner token changes it by role, with no
/// check since 0.47.0 (still labelled `owner-token+presence`); the same
/// value again writes nothing; null clears it.
#[test]
fn an_admin_or_the_owner_sets_it_by_login_id_and_each_change_is_audited() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let _p = Presence::offers(None, false);
    add_workspace();
    let admin = login("admin-01", Role::Admin);
    login("alex", Role::Member);
    login("sam", Role::Member);
    let (admin_01, alex, sam) = (id_of("admin-01"), id_of("alex"), id_of("sam"));
    assert_ne!(alex, "alex", "an id is not the username");

    let (s, v) = post(admin.clone(), json!({ "workspace": WS, "principal": "alex" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["changed"], true);
    assert_eq!(v["principal"], json!({ "id": alex, "username": "alex" }));
    let (login_id, by, at) = stored();
    assert_eq!(login_id.as_deref(), Some(alex.as_str()), "the login id is stored, never the username");
    assert_eq!(by.as_deref(), Some(format!("login:{admin_01}").as_str()));
    assert!(at.is_some_and(|t| t > 0), "{at:?}");
    assert_eq!(audit_lines(), vec![(format!("login:{admin_01}"), format!("ok sales ({WS}): none -> {alex}"))]);

    // By id, from the owner token, no check (0.47.0).
    let (s, v) = post(Caller::Owner, json!({ "workspace": WS, "principal": sam }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["previous"]["id"], json!(alex));
    assert_eq!(v["setBy"], json!(OWNER_TOKEN_PRESENCE));
    assert_eq!(stored().0.as_deref(), Some(sam.as_str()));
    assert_eq!(stored().1.as_deref(), Some("owner-token+presence"));

    // The same value: nothing written, nothing audited.
    let before = stored();
    let (s, v) = post(Caller::Owner, json!({ "workspace": WS, "principal": "sam" }));
    assert_eq!((s, v["changed"].clone()), (200, json!(false)), "{v}");
    assert_eq!(stored(), before);

    // An Owner login clears it.
    let owner = login("owner-01", Role::Owner);
    let (s, v) = post(owner, json!({ "workspace": WS, "principal": null }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["principal"], Value::Null);
    assert_eq!(stored().0, None);
    let lines = audit_lines();
    assert_eq!(lines.len(), 3, "three changes: {lines:?}");
    assert_eq!(lines[1], ("owner-token+presence".to_string(), format!("ok sales ({WS}): {alex} -> {sam}")));
    assert_eq!(lines[2], (format!("login:{}", id_of("owner-01")), format!("ok sales ({WS}): {sam} -> none")));
}

/// GET is 405; a bad body is 400; an unknown login or workspace is 404;
/// none of them writes or audits a change.
#[test]
fn bad_calls_change_nothing() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspace();
    let admin = login("admin-01", Role::Admin);
    let r = handle(admin.clone(), false, b"", "test");
    assert_eq!(r.status, "405 Method Not Allowed");
    for (body, status, code) in [
        (json!({ "principal": "admin-01" }), 400, "bad_request"),
        (json!({ "workspace": WS }), 400, "bad_request"),
        (json!({ "workspace": WS, "principal": 7 }), 400, "bad_request"),
        (json!({ "workspace": WS, "principal": "nobody-here" }), 404, "not_found"),
        (json!({ "workspace": "no-such-agent", "principal": "admin-01" }), 404, "workspace_not_found"),
    ] {
        let (s, v) = post(admin.clone(), body.clone());
        assert_eq!((s, code_of(&v)), (status, code), "{body}: {v}");
    }
    let r = handle(admin, true, b"not json", "test");
    assert_eq!(r.status, "400 Bad Request");
    assert_eq!(stored(), (None, None, None));
    assert!(audit_lines().is_empty(), "no change, no refusal of the caller: {:?}", audit_lines());
}

/// 0.47.0 (Rosson 12-05): the person an agent acts for goes by role. The
/// owner token sets it with no check on this computer (none offered here,
/// a stray confirm token ignored), audited `owner-token+presence`; a login
/// is never asked either.
#[test]
fn the_owner_token_sets_it_with_no_check() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspace();
    let admin = login("admin-01", Role::Admin);
    login("alex", Role::Member);
    let alex = id_of("alex");
    let _p = Presence::offers(None, false);
    let (s, v) = post(admin.clone(), json!({ "workspace": WS, "principal": "alex" }));
    assert_eq!(s, 200, "{v}");
    let (s, v) = post(admin, json!({ "workspace": WS, "principal": null }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(stored().0, None);
    let (s, v) = post(Caller::Owner, json!({ "workspace": WS, "principal": "alex", "confirmToken": "not-a-token" }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["setBy"], json!("owner-token+presence"));
    let (login_id, by, _) = stored();
    assert_eq!((login_id.as_deref(), by.as_deref()), (Some(alex.as_str()), Some("owner-token+presence")));
    let lines = audit_lines();
    assert!(lines.iter().all(|(_, o)| !o.starts_with("refused: ")), "{lines:?}");
    assert_eq!(lines.last(), Some(&("owner-token+presence".to_string(), format!("ok sales ({WS}): none -> {alex}"))));
}
