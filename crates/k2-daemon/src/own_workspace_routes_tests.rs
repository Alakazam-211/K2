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

fn kv(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Steward M2 (2026-12-04): every serve and chat door, read the way its
/// handler reads it. Starting the site asks a person (the `wiki.serve`
/// card); public chat stays off for everyone (410); turning either off,
/// or reading the status, is the agent's own.
#[test]
fn every_wiki_door_that_starts_the_site_or_public_chat_is_refused_and_off_is_the_agents() {
    let o = own();
    let answer = |path: &str, pairs: &[(&str, &str)]| {
        needs_person(path, &kv(pairs), &Value::Null, &o).map(|r| {
            let v: Value = serde_json::from_str(&r.body).expect("json");
            (r.status, v["error"]["code"].as_str().unwrap_or_default().to_string())
        })
    };
    let card = Some(("403 Forbidden", WIKI_SERVE_NEEDS_PERSON.to_string()));
    for (path, pairs) in [
        ("/cli/wiki/serve/on", vec![]),
        ("/cli/wiki/serve", vec![("enabled", "true")]),
        ("/cli/wiki/serve", vec![("mode", "on")]),
        ("/cli/wiki/serve", vec![("action", "start")]),
        ("/cli/wiki/serve", vec![("mode", "on"), ("enabled", "false")]),
        ("/cli/wiki/serve/off", vec![("mode", "on")]),
        ("/cli/wiki/serve/off", vec![("action", "1")]),
    ] {
        assert_eq!(answer(path, &pairs), card, "{path} {pairs:?}");
    }
    let chat = Some(("410 Gone", crate::wiki_routes::PUBLIC_CHAT_UNAVAILABLE.to_string()));
    for (path, pairs) in [
        ("/cli/wiki/serve/off", vec![("publicChat", "on")]),
        ("/cli/wiki/serve", vec![("chat", "1"), ("enabled", "false")]),
        ("/cli/wiki/serve", vec![("wiki_public_chat", "yes"), ("mode", "off")]),
        ("/cli/wiki/chat", vec![("enabled", "true")]),
        ("/cli/wiki/chat", vec![("publicChat", "yes")]),
        ("/cli/wiki/chat/off", vec![("mode", "on")]),
        ("/cli/wiki/chat/off", vec![("action", "enable")]),
    ] {
        assert_eq!(answer(path, &pairs), chat, "{path} {pairs:?}");
    }
    for (path, pairs) in [
        ("/cli/wiki/serve/off", vec![]),
        ("/cli/wiki/serve", vec![("enabled", "false")]),
        ("/cli/wiki/serve", vec![("mode", "off"), ("enabled", "true")]),
        ("/cli/wiki/serve/on", vec![("mode", "off")]),
        ("/cli/wiki/serve/off", vec![("publicChat", "off")]),
        ("/cli/wiki/chat/off", vec![]),
        ("/cli/wiki/chat", vec![("enabled", "false")]),
        ("/cli/wiki/serve/status", vec![]),
    ] {
        assert_eq!(answer(path, &pairs), None, "{path} {pairs:?}: off is the agent's own");
    }
}

/// Steward M3: the cell socket's door checks what the TCP passport door
/// does. An API cell's, a `k2 job` run's, a remote-session shell's and an
/// unplaced session's passport are refused before any handler; a session
/// of this computer reaches the route (here: its unknown workspace).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cell_door_refuses_api_job_and_remote_shell_passports() {
    let _db = k2_core::db::scoped_for_test();
    let refused = |r: CliResponse| {
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains("not_this_computers_agent"), "{}", r.body);
    };
    let body = br#"{"name":"x"}"#;
    for address in ["api-key1", "job:nightly"] {
        let p = HookPrincipal { workspace_uuid: "no-such-workspace".into(), agent_address: address.into() };
        refused(serve_cell("/cli/skills/create", true, &HashMap::new(), body, &p, &k2_core::session::SessionId::new().to_string()));
    }
    refused(serve_cell("/cli/skills/create", true, &HashMap::new(), body, &principal(), &k2_core::session::SessionId::new().to_string()));

    let sid = k2_core::session::SessionId::new();
    let session = k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
        session_id: sid,
        cols: 80,
        rows: 24,
        cwd: Some(std::path::PathBuf::from("/tmp")),
        program: Some("/bin/cat".to_string()),
        args: vec![],
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: k2_core::terminal::LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
    })
    .expect("spawn a live session");
    let short = sid.to_string()[..8].to_string();
    let shell_key = format!("{}g1-{short}", k2_core::workspace_session_handles::REMOTE_SHELL_PREFIX);
    crate::v2_session_map::register(shell_key.clone(), session.clone());
    refused(serve_cell("/cli/skills/create", true, &HashMap::new(), body, &principal(), &sid.to_string()));
    crate::v2_session_map::unregister(&shell_key);
    let tab_key = format!("tab-pane-{short}");
    crate::v2_session_map::register(tab_key.clone(), session.clone());
    let r = serve_cell("/cli/skills/create", true, &HashMap::new(), body, &principal(), &sid.to_string());
    crate::v2_session_map::unregister(&tab_key);
    session.kill();
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(
        r.body.contains("own_workspace_only") && !r.body.contains("not_this_computers_agent"),
        "a session of this computer reaches the route: {}",
        r.body
    );
}

/// A workspace registered inside the agent's folder is another workspace:
/// naming it (or a path inside it) is not naming its own.
#[test]
fn a_workspace_nested_in_its_folder_is_another_workspace() {
    let _db = k2_core::db::scoped_for_test();
    let o = own();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, 'nested', ?2, 'nestedws')",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), format!("{}/sub", o.path)],
        )
        .expect("seed nested");
    }
    assert!(o.named_by("/tmp/k2-own-ws-test/notes"), "a folder inside its own");
    assert!(!o.named_by("/tmp/k2-own-ws-test/sub"), "the nested workspace");
    assert!(!o.named_by("/tmp/k2-own-ws-test/sub/deeper"), "inside the nested workspace");
    assert!(o.named_by("/tmp/k2-own-ws-test/subway"), "a sibling folder whose name starts the same");
}

/// SHOULD (Steward): an agent never names itself like another workspace
/// (its name, handle or a handle alias, any case).
#[test]
fn an_agents_display_name_is_never_another_workspaces() {
    let _db = k2_core::db::scoped_for_test();
    let other = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, 'Postal Bot', '/tmp/k2-postal-bot-test', 'postal-bot')",
            rusqlite::params![other],
        )
        .expect("seed other");
        conn.execute("INSERT INTO project_handle_aliases (project_id, alias) VALUES (?1, 'postie')", rusqlite::params![other])
            .expect("alias");
    }
    let mine = own().id;
    for taken in ["Postal Bot", "postal bot", "POSTAL-BOT", " postie "] {
        assert!(name_taken_by_other(taken, &mine).is_some(), "{taken}");
    }
    assert_eq!(name_taken_by_other("Postal Bot", &other), None, "its own name is its own");
    assert_eq!(name_taken_by_other("Manager", &mine), None);
    let r = refused_params("/cli/workspace/set-agent-display-name", &kv(&[("name", "postal bot")]), &own()).expect("refused");
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(r.body.contains("name_taken"), "{}", r.body);
}

/// 2b-10 (the agent's own, no card): turning K2's files for its
/// workspace off (`onboarding/skip`, harness fan-out, AGENTS.md
/// generation) changes only its own workspace, and turning them back on is
/// always the agent's own too.
#[test]
fn turning_k2s_files_off_changes_only_its_own_workspace_and_on_again_is_always_allowed() {
    let home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    k2_core::db::init_for_tests();
    let seed = |tag: &str| {
        let id = uuid::Uuid::new_v4().to_string();
        let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let path = home.path().join(&handle);
        std::fs::create_dir_all(&path).expect("folder");
        let path = path.to_string_lossy().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, path])
            .expect("seed");
        (id, path)
    };
    let (a_id, a) = seed("tenone");
    let (_, b) = seed("tentwo");
    let me = HookPrincipal { workspace_uuid: a_id, agent_address: "own".into() };
    let fanout = |p: &str| k2_core::workspace::onboarding::harness_fanout_enabled(p);
    let agents_md = |p: &str| k2_core::workspace::onboarding::agents_md_generate_enabled(p);
    let b_before = (fanout(&b), agents_md(&b));
    let ok = |r: CliResponse| assert_eq!(r.status, "200 OK", "{}", r.body);
    let other = |r: CliResponse| {
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains("own_workspace_only"), "{}", r.body);
    };
    let set = |path: &str, on: bool, project: Option<&str>| {
        let mut body = serde_json::json!({ "enabled": on });
        if let Some(p) = project {
            body["project_path"] = Value::String(p.to_string());
        }
        serve(path, true, &HashMap::new(), body.to_string().as_bytes(), &me)
    };

    other(set("/cli/onboarding/set-harness-fanout-enabled", false, Some(&b)));
    other(set("/cli/onboarding/set-agents-md-generate-enabled", false, Some(&b)));
    other(serve("/cli/onboarding/skip", true, &kv(&[(CLIENT_PROJECT_KEY, b.as_str())]), b"", &me));
    assert_eq!((fanout(&b), agents_md(&b)), b_before, "another workspace never moves");

    ok(serve("/cli/onboarding/skip", true, &HashMap::new(), b"", &me));
    assert!(!fanout(&a), "skip turned its fan-out off");
    ok(set("/cli/onboarding/set-harness-fanout-enabled", true, None));
    assert!(fanout(&a), "and the agent turned it back on");
    for on in [false, true] {
        ok(set("/cli/onboarding/set-harness-fanout-enabled", on, None));
        assert_eq!(fanout(&a), on);
        ok(set("/cli/onboarding/set-agents-md-generate-enabled", on, None));
        assert_eq!(agents_md(&a), on);
    }
    assert_eq!((fanout(&b), agents_md(&b)), b_before, "another workspace never moved");
}

/// "Sessions in the Thread" (0356) changes the layout for everyone on the
/// server, so an agent can't flip it on its own workspace (PRD §10).
#[test]
fn guard_agent_passport_cannot_set_sessions_in_thread() {
    assert!(!AGENT_SET_FIELDS.contains(&"sessions_in_thread"), "not an agent field");
    let o = own();
    for v in [serde_json::json!("1"), serde_json::json!("0"), serde_json::json!(true)] {
        let b = serde_json::json!({ "project": o.path, "fields": { "sessions_in_thread": v } });
        let r = refused_body("/cli/workspace/set", &b, &o).expect("sessions_in_thread must be refused");
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains("sessions_in_thread"), "{}", r.body);
    }
    let mixed = serde_json::json!({ "project": o.path, "fields": { "pinned": true, "sessions_in_thread": "1" } });
    assert!(refused_body("/cli/workspace/set", &mixed, &o).is_some(), "one refused field refuses the batch");
}

/// The message hold's switch (0357) is the owner's or an Admin's: an
/// agent's passport can't turn its own off, and a Member login meets the
/// dispatcher's Admin floor.
#[test]
fn guard_agent_passport_cannot_set_the_message_hold() {
    assert!(!AGENT_SET_FIELDS.contains(&"hold_messages_at_prompt"), "not an agent field");
    let o = own();
    for v in [serde_json::json!("0"), serde_json::json!("1"), serde_json::json!(false)] {
        let b = serde_json::json!({ "project": o.path, "fields": { "hold_messages_at_prompt": v } });
        let r = refused_body("/cli/workspace/set", &b, &o).expect("hold_messages_at_prompt must be refused");
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        assert!(r.body.contains("hold_messages_at_prompt"), "{}", r.body);
    }
    let body = serde_json::json!({ "project": o.path, "fields": { "hold_messages_at_prompt": "0" } }).to_string();
    assert_eq!(crate::workspace_routes::agent_switch_fields_in(body.as_bytes()), vec!["hold_messages_at_prompt".to_string()], "the Admin floor covers it");
}
