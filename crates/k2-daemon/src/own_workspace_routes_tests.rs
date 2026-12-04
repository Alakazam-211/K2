//! `own_workspace_routes`: the table, the pin and the refusals (the doors
//! end to end are `tests/it_misc/own_workspace_routes_integration.rs`).

use super::*;

/// The 2c routes stay off every agent list (2026-12-04 audit): each is a
/// card the agent raises, or (2c-9, 2c-11) a route of its own elsewhere.
const KEPT_FOR_PEOPLE: &[&str] = &[
    "/cli/agent-access/set",
    "/cli/agent-access/request-on",
    "/cli/agents-create-connections",
    "/cli/dns-manage",
    "/cli/remote-instruct",
    "/cli/mail-manage",
    "/cli/agents-manage-skin",
    "/cli/agent-isolation/kernel",
    "/cli/agent-isolation/layout",
    "/cli/agent-principal/set",
    "/cli/folder-trust/decide",
    "/cli/folder-trust/reset",
    "/cli/folder-trust/forget",
    "/cli/workspace/api-key",
    "/cli/workspace/remove",
    "/cli/agent/retire",
    "/cli/wiki/location/approve",
    "/cli/agent-teams/link",
    "/cli/agent-teams/unlink",
];

#[test]
fn the_table_is_sorted_unique_and_every_route_is_an_agent_verb() {
    for w in ROUTES.windows(2) {
        assert!(w[0].path < w[1].path, "ROUTES must be sorted and unique: {} then {}", w[0].path, w[1].path);
    }
    let paths: Vec<&str> = ROUTES.iter().map(|r| r.path).collect();
    assert_eq!(paths, crate::session_token::OWN_WORKSPACE_VERBS, "the allowlist names exactly these routes");
    for r in ROUTES {
        assert!(crate::session_token::is_agent_verb(r.path), "{}: an agent verb", r.path);
        assert!(!crate::passport_routes::is_route(r.path), "{}: one table owns each route", r.path);
    }
}

#[test]
fn the_kept_routes_stay_off_the_agent_lists() {
    for p in KEPT_FOR_PEOPLE {
        assert!(!is_route(p), "{p} is a person's (a card), not own_workspace_routes'");
        assert!(!crate::session_token::OWN_WORKSPACE_VERBS.contains(p), "{p}");
        assert!(!crate::session_token::is_agent_verb(p), "{p} must not be an agent verb");
    }
    for f in crate::workspace_routes::AGENT_SWITCH_FIELDS {
        assert!(!AGENT_SET_FIELDS.contains(f), "{f}: an agent switch is never the agent's to set");
    }
}

fn principal() -> HookPrincipal {
    HookPrincipal { workspace_uuid: "no-such-workspace".into(), agent_address: "a".into() }
}

#[test]
fn a_get_on_a_write_is_405_before_anything_else() {
    for r in ROUTES.iter().filter(|r| r.method == Method::Post) {
        let resp = serve(r.path, false, &HashMap::new(), b"", &principal());
        assert_eq!(resp.status, "405 Method Not Allowed", "{}: {}", r.path, resp.body);
    }
    for r in ROUTES.iter().filter(|r| r.method == Method::Get) {
        let resp = serve(r.path, true, &HashMap::new(), b"", &principal());
        assert_eq!(resp.status, "405 Method Not Allowed", "{}: {}", r.path, resp.body);
    }
}

#[test]
fn an_unknown_workspace_is_refused_never_guessed() {
    let _db = k2_core::db::scoped_for_test();
    let resp = serve("/cli/skills/create", true, &HashMap::new(), br#"{"name":"x"}"#, &principal());
    assert_eq!(resp.status, "403 Forbidden", "{}", resp.body);
    assert!(resp.body.contains("own_workspace_only"), "{}", resp.body);
}

fn own() -> Own {
    Own { id: "11111111-2222-4333-8444-555555555555".into(), path: "/tmp/k2-own-ws-test".into(), handle: "ownws".into() }
}

#[test]
fn the_body_pin_refuses_another_workspace_and_sets_its_own() {
    let _db = k2_core::db::scoped_for_test();
    let o = own();
    let route = lookup("/cli/skills/create").expect("route");
    for other in [
        r#"{"project_path":"/tmp/someone-else","name":"x"}"#,
        r#"{"project":"/tmp/someone-else","name":"x"}"#,
        r#"{"projectId":"99999999-2222-4333-8444-555555555555","name":"x"}"#,
        r#"{"workspace_path":"/tmp/k2-own-ws-test/../other","name":"x"}"#,
        r#"{"project_path":7,"name":"x"}"#,
    ] {
        let r = pin_body(route, other.as_bytes(), &o).expect_err(other);
        assert_eq!(r.status, "403 Forbidden", "{other}");
        assert!(r.body.contains("own_workspace_only"), "{other}: {}", r.body);
    }
    for mine in [
        r#"{"name":"x"}"#,
        r#"{"project_path":"/tmp/k2-own-ws-test","name":"x"}"#,
        r#"{"project_path":"/tmp/k2-own-ws-test/","name":"x"}"#,
        r#"{"projectId":"11111111-2222-4333-8444-555555555555","name":"x"}"#,
        r#"{"workspace":"ownws","name":"x"}"#,
    ] {
        let pinned = pin_body(route, mine.as_bytes(), &o).unwrap_or_else(|r| panic!("{mine}: {}", r.body));
        let v: Value = serde_json::from_slice(&pinned).expect("json");
        assert_eq!(v["project_path"], "/tmp/k2-own-ws-test", "{mine}");
        assert_eq!(v["name"], "x", "{mine}: the rest of the body stays");
    }
    let tab = lookup("/cli/workspace/set-tab-title").expect("route");
    let v: Value = serde_json::from_slice(&pin_body(tab, br#"{"tabId":"t","title":"x"}"#, &o).unwrap_or_else(|r| panic!("pinned: {}", r.body))).expect("json");
    assert_eq!((v["project"].as_str(), v["projectId"].as_str()), (Some(o.path.as_str()), Some(o.id.as_str())));
}

#[test]
fn the_query_pin_refuses_what_the_request_named() {
    let _db = k2_core::db::scoped_for_test();
    let o = own();
    let route = lookup("/cli/project-config/get").expect("route");
    let mut p = HashMap::from([("path".to_string(), "/tmp/someone-else".to_string())]);
    assert!(pin_params(route, &mut p, &o).is_err(), "a route key naming another workspace");
    let mut p = HashMap::from([(CLIENT_PROJECT_KEY.to_string(), "/tmp/someone-else".to_string())]);
    assert!(pin_params(route, &mut p, &o).is_err(), "the client's project= claim");
    let mut p = HashMap::from([("project_id".to_string(), "99999999-2222-4333-8444-555555555555".to_string())]);
    keep_claims(&mut p);
    p.insert("project_id".into(), o.id.clone()); // what the stamp writes
    assert!(pin_params(route, &mut p, &o).is_err(), "a project_id the stamp overwrote");
    let mut p = HashMap::from([(format!("{CLAIM_PREFIX}project"), "/tmp/someone-else".to_string())]);
    keep_claims(&mut p);
    assert!(pin_params(route, &mut p, &o).is_ok(), "a claim key the request itself sent is dropped");
    let mut p = HashMap::from([("path".to_string(), o.path.clone())]);
    pin_params(route, &mut p, &o).unwrap_or_else(|r| panic!("its own: {}", r.body));
    assert_eq!(p["path"], o.path);
    assert_eq!(p["project"], o.path);
}

#[test]
fn workspace_set_takes_only_the_agents_fields() {
    let o = own();
    let ok = serde_json::json!({ "project": o.path, "fields": { "design_mode_enabled": true, "agent_mode": "manager", "default_model": "opus" } });
    assert!(refused_body("/cli/workspace/set", &ok, &o).is_none());
    for f in ["api_skip_permissions", "dns_manage_enabled", "db_agent_access", "mail_agent_send", "wiki_public_chat", "allow_remote_instruct"] {
        let b = serde_json::json!({ "project": o.path, "fields": { "pinned": true, f: "1" } });
        let r = refused_body("/cli/workspace/set", &b, &o).unwrap_or_else(|| panic!("{f} must be refused"));
        assert_eq!(r.status, "403 Forbidden");
        assert!(r.body.contains(f), "{f}: {}", r.body);
    }
}

#[test]
fn the_steps_a_person_makes_are_named_and_never_say_settings() {
    let o = own();
    let none = HashMap::new();
    let cases = [
        ("/cli/workspace/set-handle", serde_json::json!({ "handle": "new" }), HANDLE_NEEDS_PERSON),
        ("/cli/context/remove", serde_json::json!({ "id": "l1" }), CONTEXT_NEEDS_PERSON),
        ("/cli/context/set-enabled", serde_json::json!({ "id": "l1", "enabled": false }), CONTEXT_NEEDS_PERSON),
        ("/cli/wiki/serve/on", Value::Null, WIKI_SERVE_NEEDS_PERSON),
    ];
    for (path, body, code) in cases {
        let r = needs_person(path, &none, &body, &o).unwrap_or_else(|| panic!("{path}"));
        assert_eq!(r.status, "403 Forbidden", "{path}");
        let v: Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["error"]["code"], code, "{path}");
        assert!(!r.body.contains("Settings"), "{path}: {}", r.body);
    }
    assert!(needs_person("/cli/context/set-enabled", &none, &serde_json::json!({ "id": "l1", "enabled": true }), &o).is_none(), "turning a layer on is the agent's");
    let on = HashMap::from([("enabled".to_string(), "true".to_string())]);
    let off = HashMap::from([("enabled".to_string(), "false".to_string())]);
    let mode_on = HashMap::from([("mode".to_string(), "start".to_string())]);
    assert!(needs_person("/cli/wiki/serve", &on, &Value::Null, &o).is_some());
    assert!(needs_person("/cli/wiki/serve", &mode_on, &Value::Null, &o).is_some());
    assert!(needs_person("/cli/wiki/serve", &off, &Value::Null, &o).is_none(), "stopping the site is the agent's");
}

/// The Settings-wording sweep (2026-12-04): no refusal an agent meets on
/// these routes sends it to Settings; it gets the Ask line and a card, or
/// a plain reason. The refusals of the 3- fixes too.
#[test]
fn no_agent_facing_refusal_of_these_routes_says_settings() {
    let o = own();
    let mut texts: Vec<String> = vec![
        own_only(OTHER_WORKSPACE).body,
        crate::agent_identity_routes::agent_cannot_rename().body,
        refused_params("/cli/agents/launch", &HashMap::from([("command".to_string(), "x".to_string())]), &o).expect("refused").body,
        refused_params("/cli/agents/create", &HashMap::from([("name".to_string(), "a/b".to_string())]), &o).expect("refused").body,
        refused_body("/cli/workspace/set", &serde_json::json!({ "fields": { "api_skip_permissions": "1" } }), &o).expect("refused").body,
    ];
    for path in ["/cli/workspace/set-handle", "/cli/context/remove", "/cli/wiki/serve/on"] {
        texts.push(needs_person(path, &HashMap::new(), &serde_json::json!({}), &o).expect("refused").body);
    }
    for t in texts {
        assert!(!t.contains("Settings"), "an agent-facing refusal says Settings: {t}");
    }
}
