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
/// line records the change. The owner token, with this computer's check,
/// changes it (`owner-token+presence`); the same value again writes
/// nothing; null clears it.
#[test]
fn an_admin_or_the_owner_sets_it_by_login_id_and_each_change_is_audited() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let _p = Presence::approving();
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

    // By id, from the owner token, with this computer's check.
    let (s, v) = post(Caller::Owner, json!({ "workspace": WS, "principal": sam }));
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["previous"]["id"], json!(alex));
    assert_eq!(v["setBy"], json!(OWNER_TOKEN_PRESENCE));
    assert_eq!(stored().0.as_deref(), Some(sam.as_str()));
    assert_eq!(stored().1.as_deref(), Some("owner-token+presence"));
    assert_eq!(
        seam::last_prompt().as_deref(),
        Some(format!("{}: set the person agent {WS} acts for{}", k2_core::brand::PRODUCT_NAME, presence::ASKED_BY_OWNER_KEY).as_str()),
        "this computer's prompt names the step"
    );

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

/// Steward (B-7 fix): any unfenced agent can read the owner token, so the
/// owner token alone never sets the person an agent acts for. With no
/// check (a server with none of its own, no confirm token, an empty one,
/// or a token no check minted) or a declined prompt, it gets
/// `owner_login_gate`'s refusal unchanged: 403, naming the confirm to get
/// (`owner-login` for `principal:<workspace id>`). Nothing is written and
/// each refusal is audited. A login doesn't take the check (no prompt). The
/// owner token with the check sets it, audited `owner-token+presence`.
#[test]
fn the_owner_token_without_this_computers_check_is_refused() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    add_workspace();
    let admin = login("admin-01", Role::Admin);
    login("alex", Role::Member);
    let alex = id_of("alex");
    {
        // A login is a person who signed in with its own password: no
        // prompt, even where it would be declined.
        let _p = Presence::offers(Some(presence::LOCAL_AUTH), false);
        let (s, v) = post(admin.clone(), json!({ "workspace": WS, "principal": "alex" }));
        assert_eq!(s, 200, "{v}");
        assert!(seam::last_prompt().is_none(), "a login is never asked this computer's check");
        let (s, v) = post(admin, json!({ "workspace": WS, "principal": null }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(stored().0, None);
    }
    // The row as the admin left it (cleared, by the admin): no owner-token
    // refusal below may change any of its three columns.
    let row_before = stored();
    assert_eq!(row_before.1, Some(format!("login:{}", id_of("admin-01"))));
    let changes_before = audit_lines().len();
    {
        // No check of its own here (a Linux server): the confirm token is
        // required, and none (or an empty one) is 403.
        let _p = Presence::offers(None, false);
        for body in [json!({ "workspace": WS, "principal": "alex" }), json!({ "workspace": WS, "principal": "alex", "confirmToken": "  " })] {
            let (s, v) = post(Caller::Owner, body.clone());
            assert_eq!((s, code_of(&v)), (403, presence::CODE), "{body}: {v}");
            assert_eq!(
                (v["confirm"]["action"].as_str(), v["confirm"]["secretId"].as_str()),
                (Some(presence::OWNER_LOGIN), Some(format!("principal:{WS}").as_str())),
                "the refusal names the confirm to get: {v}"
            );
        }
        // A token no check minted: refused (by the vault's confirm store,
        // or because this test process has no vault open).
        let (s, v) = post(Caller::Owner, json!({ "workspace": WS, "principal": "alex", "confirmToken": "not-a-token" }));
        assert!(matches!((s, code_of(&v)), (403, presence::CODE) | (503, "vault_not_open")), "{s} {v}");
        assert_eq!(stored(), row_before, "nothing written without the check");
    }
    {
        // A Mac or a Windows PC: its prompt, declined.
        let _p = Presence::offers(Some(presence::LOCAL_AUTH), false);
        let (s, v) = post(Caller::Owner, json!({ "workspace": WS, "principal": "alex" }));
        assert_eq!((s, code_of(&v)), (403, "confirm_failed"), "{v}");
        assert_eq!(stored(), row_before, "nothing written on a declined prompt");
    }
    let lines = audit_lines();
    let refusals = &lines[changes_before..];
    assert_eq!(refusals.len(), 4, "each refusal is audited: {lines:?}");
    assert!(refusals.iter().all(|(u, o)| u == "owner-token" && o.starts_with("refused: ")), "{refusals:?}");
    {
        let _p = Presence::approving();
        let (s, v) = post(Caller::Owner, json!({ "workspace": WS, "principal": "alex" }));
        assert_eq!(s, 200, "{v}");
        assert_eq!(v["setBy"], json!("owner-token+presence"));
        let (login_id, by, _) = stored();
        assert_eq!((login_id.as_deref(), by.as_deref()), (Some(alex.as_str()), Some("owner-token+presence")));
        assert_eq!(audit_lines().last(), Some(&("owner-token+presence".to_string(), format!("ok sales ({WS}): none -> {alex}"))));
    }
}
