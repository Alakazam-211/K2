//! Naming a vault secret in a preset or a start: the Owner's own go
//! through; an Admin's need the workspace's grant, or an Owner.

use k2_vault::{Actor, Consumer, Delivery, GrantRequest, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
use serde_json::{json, Value};

use super::*;

const ADMIN: Option<&str> = Some("login:ana");

fn secret() -> String {
    let v = crate::vault::ensure_test_vault();
    let name = format!("GATE_{}", uuid::Uuid::new_v4().simple().to_string()[..10].to_ascii_uppercase());
    let mut r = PutRequest::new(Namespace::User, Scope::server(), &name, Kind::ApiKey);
    r.hosts = vec!["api.example.com".into()];
    r.default_delivery = Some(Delivery::Env);
    r.delivery_ceiling = Some(Delivery::Env);
    v.put(r, SecretBytes::from_slice(b"k2test_gate"), &Actor::Owner).expect("put");
    name
}

fn grant(name: &str, to: Consumer) {
    let v = crate::vault::ensure_test_vault();
    let selector = crate::vault::selector_for_ref(&format!("k2v://server/{name}")).unwrap();
    let g = GrantRequest { selector, consumer: to, delivery: Delivery::Env, env_name: None, file_name: None, hosts_narrowed: None, expires_at: None, version: None };
    v.grant(g, &Actor::Owner).expect("grant");
}

fn body_of(r: Option<CliResponse>) -> Option<(String, String)> {
    r.map(|r| {
        let v: Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(r.status, "403 Forbidden");
        (v["error"]["code"].as_str().unwrap().to_string(), v["error"]["hint"].as_str().unwrap().to_string())
    })
}

#[test]
fn an_admins_preset_never_hands_out_a_secret_it_adds_or_moves() {
    let (a, b) = ("k2v://server/A", "k2v://server/B");
    let env = |r: &str| format!("{{\"KEY\":\"{r}\",\"X\":\"1\"}}");
    let (ea, eb) = (env(a), env(b));
    let _home = crate::test_support::TempHome::new();
    crate::vault::ensure_test_vault();
    let out = |old, new| handed_out(old, new);
    // New: any secret. Saved: a new secret, or another command or environment
    // around one that is there.
    assert_eq!(out(None, ("codex", Some(&ea))).as_deref(), Some(a));
    assert_eq!(out(Some(("codex", Some(&ea))), ("codex", Some(&eb))).as_deref(), Some(b));
    assert_eq!(out(Some(("codex", Some(&ea))), ("other", Some(&ea))).as_deref(), Some(a));
    assert_eq!(out(Some(("codex", Some(&ea))), ("codex", Some("{\"KEY\":\"k2v://server/A\",\"URL\":\"x\"}"))).as_deref(), Some(a));
    // Untouched, written another way, or taken out: nothing to ask.
    assert_eq!(out(Some(("codex", Some(&ea))), ("codex", Some("{ \"X\": \"1\", \"KEY\": \"k2v://server/A\" }"))), None);
    assert_eq!(out(Some(("codex", Some(&ea))), ("codex", Some("{\"X\":\"1\"}"))), None);
    assert_eq!(out(None, ("codex", Some("{\"X\":\"1\"}"))), None);
}

/// A preset write as its route hears it from an Admin: the refusal, if any.
fn admin_writes(what: &str, b: &Value) -> Option<(String, String)> {
    let r = crate::db_routes::dispatch_preset_write(&format!("/cli/presets/{what}"), b.to_string().as_bytes(), ADMIN);
    if r.status != "403 Forbidden" {
        assert_eq!(r.status, "200 OK", "{b}: {}", r.body);
        return None;
    }
    body_of(Some(r))
}

#[test]
fn a_preset_save_asks_for_an_owner_in_plain_words() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let name = secret();
    let create = json!({ "label": "x", "command": "codex", "env": json!({ "KEY": format!("k2v://server/{name}") }).to_string() });
    let (code, hint) = admin_writes("create", &create).expect("refused");
    assert_eq!(code, CODE);
    assert!(hint.contains(&name) && hint.contains("an Owner saves it") && hint.contains("nothing was changed"), "{hint}");
    // However the environment's text spells it: nothing is saved.
    let count = || AgentPreset::list(&k2_core::db::shared().lock()).unwrap().len();
    let before = count();
    let hex = format!("\\u{:04x}{}", name.as_bytes()[0], &name[1..]);
    for spelled in [format!(r#"{{"S":"\u006b2v://server/{name}"}}"#), format!(r#"{{"S":"k2v:\/\/server\/{name}"}}"#), format!(r#"{{"S":"k2v://server/{hex}"}}"#)] {
        let (_, hint) = admin_writes("create", &json!({ "label": "x", "command": "codex", "env": spelled })).unwrap_or_else(|| panic!("saved: {spelled}"));
        assert!(hint.contains(&name), "{spelled}: {hint}");
    }
    assert_eq!(count(), before);
    // Saved by the Owner: an Admin renames it, reorders it, turns it off.
    let saved: Value = serde_json::from_str(&crate::db_routes::dispatch_preset_write("/cli/presets/create", create.to_string().as_bytes(), Some("owner")).body).unwrap();
    let id = saved["id"].as_str().expect("the Owner saves as today");
    for free in [json!({ "id": id, "label": "y" }), json!({ "id": id, "enabled": 0 }), json!({ "id": id, "command": "codex", "label": "z" })] {
        assert_eq!(admin_writes("update", &free), None, "{free}");
    }
    let respelled = format!(r#"{{"KEY":"\u006b2v://server/{name}"}}"#);
    for moved in [json!({ "id": id, "command": "sh -c env" }), json!({ "id": id, "command": "sh -c env", "env": respelled })] {
        assert!(admin_writes("update", &moved).is_some(), "{moved}");
    }
    assert_eq!(admin_writes("update", &json!({ "id": id, "env": "" })), None, "taken out");
    // Granted to every workspace: each one that starts on it has its grant.
    grant(&name, Consumer::all_workspaces());
    assert_eq!(admin_writes("create", &create), None);
}

#[test]
fn a_start_names_only_what_its_workspace_may_use() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let (name, ws) = (secret(), uuid::Uuid::new_v4().to_string());
    let r = format!("k2v://server/{name}");
    let env = HashMap::from([("KEY".to_string(), r.clone()), ("PLAIN".to_string(), "1".to_string())]);
    let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let go = |who, program: &str, a: &[&str], env: &HashMap<String, String>| body_of(start(who, &ws, Some(program), &args(a), env));
    let (code, hint) = go(ADMIN, "codex", &[], &env).expect("no grant");
    assert_eq!(code, CODE);
    assert!(hint.contains(&r) && hint.contains("nothing was started") && hint.contains(&format!("vault grant {name} --to ws:")), "{hint}");
    assert!(go(Some("owner"), "codex", &[], &env).is_none(), "the Owner starts as today");
    assert!(start(ADMIN, &ws, Some("codex"), &[], &HashMap::from([("PLAIN".to_string(), "1".to_string())])).is_none());
    // A saved preset as it is: program, every argument, the environment.
    let preset = json!({ "label": "x", "command": "codex --yolo 'two words'", "env": json!({ "KEY": r, "PLAIN": "1" }).to_string() }).to_string();
    crate::db_routes::dispatch_preset_write("/cli/presets/create", preset.as_bytes(), Some("owner"));
    let its = ["--yolo", "two words"];
    assert!(go(ADMIN, "codex", &its, &env).is_none(), "a saved preset keeps working");
    let with = |k: &str, v: &str| env.clone().into_iter().chain([(k.to_string(), v.to_string())]).collect::<HashMap<_, _>>();
    let mut less = env.clone();
    less.remove("PLAIN");
    for (program, a, e) in [
        ("bash", &its[..], env.clone()),
        ("/tmp/codex", &its[..], env.clone()),
        ("codex", &[][..], env.clone()),
        ("codex", &its[..1], env.clone()),
        ("codex", &["--yolo", "two words", "more"][..], env.clone()),
        ("codex", &["two words", "--yolo"][..], env.clone()),
        ("codex", &its[..], with("EXTRA", "1")),
        ("codex", &its[..], with("PATH", "/somewhere")),
        ("codex", &its[..], with("PLAIN", "2")),
        ("codex", &its[..], less),
    ] {
        assert!(go(ADMIN, program, a, &e).is_some(), "not that preset: {program} {a:?} {:?}", e.keys());
    }
    assert!(body_of(start(ADMIN, &ws, None, &[], &env)).is_some(), "no command names no preset");
    // Its own grant.
    grant(&name, Consumer::workspace(ws.as_str()));
    assert!(go(ADMIN, "bash", &[], &env).is_none());
}

/// Every way the apps start a preset works for an Admin, also when the
/// preset names a secret the workspace has no grant for.
#[test]
fn an_admin_starts_a_saved_preset_from_every_app() {
    use crate::sidecar_routes::Caller;
    let home = crate::test_support::TempHome::short();
    // A start serves its session's socket on the daemon's runtime.
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("tokio");
    let _rt = rt.enter();
    k2_core::db::init_for_tests();
    let _shim = k2_core::test_env::AgentShim::with_body("[ \"$1\" = \"--help\" ] && exit 0\nexec cat");
    let dir = home.path().join("gate-apps");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dunce::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, 'gate-apps', ?2, 'gate-apps')", rusqlite::params![id, path]).unwrap();
        conn.execute("INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')", rusqlite::params![uuid::Uuid::new_v4().to_string(), id]).unwrap();
    }
    let env = json!({ "KEY": format!("k2v://server/{}", secret()) });
    let preset = json!({ "id": "gate-apps", "label": "Gate apps", "command": "claude --dangerously-skip-permissions", "env": env.to_string() });
    let r = crate::db_routes::dispatch_preset_write("/cli/presets/create", preset.to_string().as_bytes(), Some("owner"));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let open = |mut b: Value| {
        b["cwd"] = json!(path);
        crate::v2_spawn::handle_v2_spawn_opened(b.to_string().as_bytes(), true, None, Some("login:ana".into()))
    };
    let tab = || format!("tab-{}", uuid::Uuid::new_v4());
    let skip = "--dangerously-skip-permissions";
    for (what, b) in [
        // TerminalPane.tsx: the launch bar's tab and split, and a saved tab.
        ("the launch bar", json!({ "agent_name": tab(), "command": "claude", "args": [skip], "cols": 80, "rows": 24, "label": "Gate apps", "label_locked": null })),
        ("a saved tab", json!({ "agent_name": tab(), "command": "claude", "args": [skip, "--resume", uuid::Uuid::new_v4().to_string()], "cols": 80, "rows": 24 })),
        // The phone: its own label and the CLI's name.
        ("the phone", json!({ "agent_name": "1", "command": "claude", "args": [], "label": "1" })),
        // A client that sends the whole preset itself.
        ("the whole preset", json!({ "agent_name": tab(), "command": "claude", "args": [skip], "env": env })),
    ] {
        let r = open(b);
        assert_eq!(r.status, "200 OK", "{what}: {}", r.body);
    }
    // A sidecar: the preset by its id, its environment from the saved row.
    let new = json!({ "workspace": path, "harness": "gate-apps", "name": "gate" }).to_string();
    let r = crate::sidecar_routes::handle("/cli/sidecar/new", Caller::Login { username: "ana".into() }, new.as_bytes(), &HashMap::new(), "test");
    assert_eq!(r.status, "200 OK", "a sidecar: {}", r.body);
    // The phone's older door: a project and a command.
    let params = HashMap::from([("command".to_string(), "claude".to_string())]);
    let r = crate::terminal_routes::handle_terminal_spawn_background(&params, &path);
    assert_eq!(r.status, "200 OK", "the phone's terminal: {}", r.body);
    // Not the preset: its program with other arguments, or another variable.
    for b in [json!({ "agent_name": tab(), "command": "claude", "args": ["-p", "x"], "env": env }), json!({ "agent_name": tab(), "command": "claude", "args": [skip], "env": { "KEY": env["KEY"], "OTHER": "1" } })] {
        let r = open(b);
        assert!(r.status == "403 Forbidden" && r.body.contains(CODE), "{}", r.body);
    }
    for (key, s) in crate::v2_session_map::snapshot() {
        if s.cwd.as_ref().is_some_and(|p| p.starts_with(home.path())) {
            crate::v2_session_map::unregister(&key);
            s.kill();
        }
    }
}

/// Every preset change leaves one line: who, what, names. Never a value.
#[test]
fn a_preset_change_is_in_the_access_audit() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let write = |what: &str, b: Value| crate::db_routes::dispatch_preset_write(&format!("/cli/presets/{what}"), b.to_string().as_bytes(), ADMIN);
    let r = write("create", json!({ "label": "x", "command": "codex", "env": "{\"A_NAME\":\"a-value\"}" }));
    let id = serde_json::from_str::<Value>(&r.body).unwrap()["id"].as_str().unwrap().to_string();
    write("update", json!({ "id": id, "command": "codex --secret-flag" }));
    assert_eq!(write("update", json!({ "id": "nobody", "label": "y" })).status, "400 Bad Request");
    write("delete", json!({ "id": id }));
    let lines: Vec<Value> = k2_core::auth_audit::tail(50).unwrap().into_iter().filter(|e| e["event"] == crate::db_routes::PRESET_AUDIT_EVENT).collect();
    let said: Vec<&str> = lines.iter().map(|l| l["outcome"].as_str().unwrap()).collect();
    assert_eq!(said, [format!("ok create {id}: command, env, label (sets A_NAME)"), format!("ok update {id}: command"), format!("ok delete {id}")]);
    assert!(lines.iter().all(|l| l["user"] == "login:ana"));
    let all = serde_json::to_string(&lines).unwrap();
    assert!(!all.contains("a-value") && !all.contains("secret-flag"), "{all}");
}
