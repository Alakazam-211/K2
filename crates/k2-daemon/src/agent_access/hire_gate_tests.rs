//! A person's hire or setup step (`hire_gate`), 0.47.0 (Rosson 12-05): each
//! door, run as the owner, makes the agent with the switches the person
//! picked turned on (as in 0.46.19), and says nothing is left off. Bite: put
//! the 0.46.20 all-off step back (`presence::gate` refusing inside
//! `with_switches_off`) → `each_hire_door_turns_on_what_the_person_picked`
//! fails.

use serde_json::{json, Value};

use super::hire_gate;
use super::presence::CONFIRM_REQUIRED;
use crate::cli_response::CliResponse;
use crate::compute_routes::Who;
use crate::routes::http::V1Principal;

fn uniq(prefix: &str) -> String {
    format!("{prefix}-{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
}

fn json_of(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{}: {e}: {}", r.status, r.body))
}

/// Run hire door `path` as the owner token: `(the new agent's id, the
/// answer)`. The request carries a stray `confirmTokens`: a hire takes none.
fn run(path: &str) -> (String, Value) {
    crate::hire_routes::test_support::ensure_test_root();
    crate::hire_permissions::install();
    let stray = json!({ "agents_hire": "tok" });
    let r = match path {
        crate::hire_routes::CLI_HIRE => {
            let b = json!({ "template": "lead", "name": uniq("Lead"), "launch": false, "confirmTokens": stray });
            crate::hire_routes::handle_cli(path, Who::Owner, true, b.to_string().as_bytes(), &Default::default(), None)
        }
        "/v1/w" => {
            let folder = crate::hire_routes::test_support::ensure_test_root().join(uniq("lead")).to_string_lossy().into_owned();
            let b = json!({ "path": folder, "template": "lead", "confirmTokens": stray });
            crate::v1_hire::handle_v1_hire(&V1Principal::Owner, b.to_string().as_bytes())
        }
        crate::first_run_routes::KESSEL_PATH => {
            crate::vault::ensure_test_vault();
            k2_core::app_settings::update(json!({ "kesselFirstRun": true })).expect("flag");
            {
                let db = k2_core::db::shared();
                let conn = db.lock();
                conn.execute(
                    "INSERT OR IGNORE INTO llm_accounts (id, tool, label, kind, created_at, state) VALUES ('acct-codex', 'codex', 'work', 'subscription', 1, 'signed_in')",
                    [],
                )
                .expect("sign in");
            }
            let b = json!({ "tool": "codex", "confirmTokens": stray });
            crate::first_run_routes::handle_as(true, path, b.to_string().as_bytes(), &crate::notify_routes::Actor::owner_token(), false)
        }
        other => panic!("{other} is a hire door with no test: add it here"),
    };
    assert_eq!(r.status, "200 OK", "{path}: {}", r.body);
    let v = json_of(&r);
    let id = v["id"].as_str().or_else(|| v["workspaceId"].as_str()).unwrap_or_else(|| panic!("{path}: no id: {v}")).to_string();
    (id, v)
}

/// The hire door `path`: the agent is made, "Let this agent hire agents"
/// (which the template asks for) is on, and nothing is listed as left off.
fn turns_on(path: &str) {
    // Its own database: one Kessel per server.
    let _db = k2_core::db::scoped_for_test();
    // Kessel's door starts its pinned chat when the picked tool can run.
    // This plain test has no runtime for a live session's observer, so no
    // harness may: an empty shim dir (the agent-spawn guard runs only shims)
    // and the env lock both TempHome and EnvVar hold, so a parallel test's
    // `codex` shim (chat_refresh, agent_harness, v2_spawn) is never in view.
    let home = crate::test_support::TempHome::new();
    let shims = home.path().join("no-agent-shims");
    std::fs::create_dir_all(&shims).expect("shim dir");
    let _no_harness = k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::SHIM_DIR_ENV, &shims);
    let (id, v) = run(path);
    assert!(crate::first_run_grants::switch_on(&id, "agents_hire"), "{path}: the switch the person picked stayed off: {v}");
    assert!(v.get("turnOn").is_none() && v.get("turnOnRequest").is_none(), "{path}: nothing is left off: {v}");
}

#[test]
fn each_hire_door_turns_on_what_the_person_picked() {
    for path in [crate::hire_routes::CLI_HIRE, "/v1/w", crate::first_run_routes::KESSEL_PATH] {
        turns_on(path);
    }
}

/// What stayed off, in words: the batch's switches and, apart, the
/// desktop-only ones (each turned on by itself at the desktop); the batch
/// request leaves those out.
#[test]
fn the_notice_names_each_switch_and_keeps_the_desktop_only_set_apart() {
    let left = |toggle: &str, label: &str, code: &str| hire_gate::Left { toggle: toggle.into(), label: label.into(), handle: "ops".into(), code: code.into() };
    let all = vec![
        left("agents_hire", "Let this agent hire agents", CONFIRM_REQUIRED),
        left("app_core:db", "What its Apps may use: Database", CONFIRM_REQUIRED),
        left("vault_manage", "Let this agent manage server-wide secrets", super::DESKTOP_ONLY),
    ];
    let n = hire_gate::notice_text(&all, &[]).expect("words");
    assert_eq!(
        n,
        "These switches are off: Let this agent hire agents, What its Apps may use: Database. Turn them on in Settings → Agents → ops → Permissions; one confirm (Touch ID or your password) turns them all on. Turn each of these on by itself at the desktop: Let this agent manage server-wide secrets."
    );
    let mut v = json!({ "ok": true });
    hire_gate::add_notice(&mut v, &all);
    assert_eq!(v["turnOnRequest"]["body"]["toggles"], json!(["agents_hire", "app_core:db"]), "{v}");
    assert_eq!((v["turnOn"][1]["toggle"].as_str(), v["turnOn"][1]["core"].as_str()), (Some("app_core"), Some("db")), "{v}");
    assert_eq!(v["turnOn"][2]["desktopOnly"], json!(true), "{v}");
    // Only the desktop-only set: no batch request.
    let mut v = json!({ "ok": true });
    hire_gate::add_notice(&mut v, &all[2..]);
    assert!(v.get("turnOnRequest").is_none(), "{v}");
    assert!(hire_gate::notice_text(&[], &[]).is_none());
}

/// A step that makes several agents (a recipe): each switch a person's
/// step asks for passes the gate, and nothing is left off.
#[test]
fn a_step_with_several_agents_leaves_nothing_off() {
    let _home = crate::test_support::TempHome::new();
    let (a, b) = (super::tests::seed("rcpa"), super::tests::seed("rcpb"));
    let ((), left) = hire_gate::with_switches_off(|| {
        for (ws, t) in [(&a, "agents_hire"), (&b, "agents_hire"), (&b, "agents_manage")] {
            let r = super::presence::require_for_loosening(&super::presence::Credential::OwnerToken, &super::presence::Loosening::new(&ws.id, t, None), super::presence::Proof::None);
            assert!(r.is_ok(), "a person's step turns the switch on");
        }
    });
    assert!(left.is_empty(), "{left:?}");
}
