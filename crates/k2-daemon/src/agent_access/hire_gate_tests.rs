//! A person's hire or setup step (`hire_gate`): each door, run as the owner,
//! makes the agent with its switches off and says which, and how to turn
//! them on. `presence_tests` runs this for every hire door in
//! `presence::DOORS`.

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
/// stays off, and the answer names it, says where to turn it on and
/// carries the one request that turns it on.
pub(super) fn leaves_off(path: &str) {
    // Its own database: one Kessel per server.
    let _db = k2_core::db::scoped_for_test();
    let (id, v) = run(path);
    let handle = crate::sidecar_routes::workspace_by_id(&id).expect("the agent").handle;
    assert!(!crate::first_run_grants::switch_on(&id, "agents_hire"), "{path}: the switch went on at a hire: {v}");
    let notice = v["notice"].as_str().unwrap_or_else(|| panic!("{path}: no notice: {v}"));
    assert!(notice.starts_with("These switches are off: ") && notice.contains("Let this agent hire agents"), "{path}: {notice}");
    assert!(notice.contains(&format!("Settings → Agents → {handle} → Permissions")), "{path}: {notice}");
    let turn_on = v["turnOn"].as_array().unwrap_or_else(|| panic!("{path}: {v}"));
    let hire_on = turn_on.iter().find(|n| n["toggle"] == "agents_hire").unwrap_or_else(|| panic!("{path}: agents_hire not listed: {v}"));
    assert_eq!((hire_on["setting"].as_str(), hire_on["desktopOnly"].as_bool()), (Some("Let this agent hire agents"), Some(false)), "{path}");
    let req = &v["turnOnRequest"];
    assert_eq!(req["route"], json!(super::SET), "{path}");
    assert_eq!((req["body"]["workspace"].as_str(), req["body"]["value"].as_bool()), (Some(handle.as_str()), Some(true)), "{path}");
    assert!(req["body"]["toggles"].as_array().is_some_and(|t| t.contains(&json!("agents_hire"))), "{path}: {v}");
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

/// A person's dry run lists the switches the real hire will make off.
#[test]
fn a_persons_dry_run_lists_what_the_hire_makes_off() {
    let _home = k2_core::test_env::TempHome::new();
    crate::hire_routes::test_support::ensure_test_root();
    crate::hire_permissions::install();
    let b = json!({ "template": "lead", "name": uniq("Lead"), "dryRun": true });
    let r = crate::hire_routes::handle_cli(crate::hire_routes::CLI_HIRE, Who::Owner, true, b.to_string().as_bytes(), &Default::default(), None);
    let v = json_of(&r);
    let after = v["turnOnAfter"].as_array().unwrap_or_else(|| panic!("{v}"));
    let hire_on = after.iter().find(|c| c["permission"] == "agents.hire").unwrap_or_else(|| panic!("{v}"));
    assert_eq!((hire_on["toggle"].as_str(), hire_on["setting"].as_str()), (Some("agents_hire"), Some("Let this agent hire agents")));
}

/// A step that makes several agents (a recipe) keeps each agent's switches
/// apart: the same switch on two agents is listed for each, and each agent
/// gets its own turn-on request, never merged under the first.
#[test]
fn a_step_with_several_agents_builds_one_request_per_agent() {
    let _home = crate::test_support::TempHome::new();
    let (a, b) = (super::tests::seed("rcpa"), super::tests::seed("rcpb"));
    let ((), left) = hire_gate::with_switches_off(|| {
        for (ws, t) in [(&a, "agents_hire"), (&b, "agents_hire"), (&b, "agents_manage")] {
            let r = super::presence::require_for_loosening(&super::presence::Credential::OwnerToken, &super::presence::Loosening::new(&ws.id, t, None), super::presence::Proof::None);
            assert!(r.is_err(), "a step never turns a switch on");
        }
    });
    assert_eq!(left.len(), 3, "{left:?}");
    let mut v = json!({ "ok": true });
    hire_gate::add_notice(&mut v, &left);
    assert!(v.get("turnOnRequest").is_none(), "two agents: no single request: {v}");
    assert_eq!(
        v["turnOnRequests"],
        json!([
            { "route": super::SET, "body": { "workspace": a.handle, "toggles": ["agents_hire"], "value": true } },
            { "route": super::SET, "body": { "workspace": b.handle, "toggles": ["agents_hire", "agents_manage"], "value": true } },
        ]),
        "{v}"
    );
    assert_eq!(v["turnOn"][0]["workspace"], json!(a.handle));
    let n = v["notice"].as_str().expect("notice");
    assert!(n.contains(&format!("For {}: These switches are off: Let this agent hire agents.", a.handle)), "{n}");
    assert!(n.contains(&format!("Settings → Agents → {} → Permissions", b.handle)), "{n}");
}
