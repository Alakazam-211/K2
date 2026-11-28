//! A person's hire or setup step (`hire_gate`): each door, run as the owner
//! without its confirms, makes the agent with its switches off and lists
//! each with the confirm it takes. `presence_tests` runs this for every
//! hire door in `presence::DOORS`.

use serde_json::{json, Value};

use super::hire_gate;
use super::presence::{CONFIRM_ACTION, CONFIRM_REQUIRED};
use crate::cli_response::CliResponse;
use crate::compute_routes::Who;
use crate::routes::http::V1Principal;

fn uniq(prefix: &str) -> String {
    format!("{prefix}-{}", &uuid::Uuid::new_v4().simple().to_string()[..10])
}

fn json_of(r: &CliResponse) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{}: {e}: {}", r.status, r.body))
}

/// Run hire door `path` as the owner token with no confirms: `(the new
/// agent's id, the answer)`.
fn run(path: &str) -> (String, Value) {
    crate::hire_routes::test_support::ensure_test_root();
    crate::hire_permissions::install();
    let r = match path {
        crate::hire_routes::CLI_HIRE => {
            let b = json!({ "template": "lead", "name": uniq("Lead"), "launch": false });
            crate::hire_routes::handle_cli(path, Who::Owner, true, b.to_string().as_bytes(), &Default::default(), None)
        }
        "/v1/w" => {
            let folder = crate::hire_routes::test_support::ensure_test_root().join(uniq("lead")).to_string_lossy().into_owned();
            let b = json!({ "path": folder, "template": "lead" });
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
            let b = json!({ "tool": "codex" });
            crate::first_run_routes::handle_as(true, path, b.to_string().as_bytes(), &crate::notify_routes::Actor::owner_token(), false)
        }
        other => panic!("{other} is a hire door with no test: add it here"),
    };
    assert_eq!(r.status, "200 OK", "{path}: {}", r.body);
    let v = json_of(&r);
    let id = v["id"].as_str().or_else(|| v["workspaceId"].as_str()).unwrap_or_else(|| panic!("{path}: no id: {v}")).to_string();
    (id, v)
}

/// The hire door `path` without its confirms: the agent is made, "Let this
/// agent hire agents" stays off, and the answer lists it with its confirm.
pub(super) fn leaves_off(path: &str) {
    // Its own database: one Kessel per server.
    let _db = k2_core::db::scoped_for_test();
    let (id, v) = run(path);
    let handle = crate::sidecar_routes::workspace_by_id(&id).expect("the agent").handle;
    assert!(!crate::first_run_grants::switch_on(&id, "agents_hire"), "{path}: the switch went on without its confirm: {v}");
    assert!(v["notice"].as_str().is_some_and(|n| n.starts_with("Turn these on in Settings: ")), "{path}: {v}");
    let needs = v["needsConfirm"].as_array().unwrap_or_else(|| panic!("{path}: {v}"));
    let hire_on = needs.iter().find(|n| n["toggle"] == "agents_hire").unwrap_or_else(|| panic!("{path}: agents_hire not listed: {v}"));
    assert_eq!(hire_on["secretId"], json!(hire_gate::bound(&handle, "agents_hire")), "{path}");
    assert_eq!((hire_on["action"].as_str(), hire_on["code"].as_str()), (Some(CONFIRM_ACTION), Some(CONFIRM_REQUIRED)), "{path}");
}

/// The confirm sheet names a hire's switch and the agent being hired, which
/// may not exist yet; a binding that names no switch is refused.
#[test]
fn the_confirm_sheet_reads_a_hires_binding() {
    let ok = hire_gate::confirm_reason("hire:ops:agents_hire").expect("a hire binding").expect("words");
    assert!(ok.contains("ops") && ok.contains("hire agents"), "{ok}");
    assert!(hire_gate::confirm_reason("hire:ops:no_such_switch").expect("a hire binding").is_err());
    assert!(hire_gate::confirm_reason("hire::agents_hire").expect("a hire binding").is_err());
    assert!(hire_gate::confirm_reason("ws1:agents_hire").is_none(), "a live agent's binding isn't a hire's");
}

/// `confirmTokens` is an object of strings, or absent.
#[test]
fn confirm_tokens_are_an_object_of_strings() {
    assert!(hire_gate::tokens_of(&json!({})).expect("absent").is_empty());
    let t = hire_gate::tokens_of(&json!({ "confirmTokens": { "agents_hire": " t1 " } })).expect("ok");
    assert_eq!(t.get("agents_hire").map(String::as_str), Some("t1"));
    for bad in [json!({ "confirmTokens": "t1" }), json!({ "confirmTokens": { "agents_hire": 1 } }), json!({ "confirmTokens": ["t1"] })] {
        let r = hire_gate::tokens_of(&bad).expect_err("refused");
        assert_eq!(r.status, "400 Bad Request", "{bad}");
    }
}

/// A person's dry run lists the confirm each switch it would grant takes.
#[test]
fn a_persons_dry_run_lists_its_confirms() {
    let _home = k2_core::test_env::TempHome::new();
    crate::hire_routes::test_support::ensure_test_root();
    crate::hire_permissions::install();
    let b = json!({ "template": "lead", "name": uniq("Lead"), "dryRun": true });
    let r = crate::hire_routes::handle_cli(crate::hire_routes::CLI_HIRE, Who::Owner, true, b.to_string().as_bytes(), &Default::default(), None);
    let v = json_of(&r);
    let handle = v["handle"].as_str().expect("handle");
    let confirms = v["confirms"].as_array().unwrap_or_else(|| panic!("{v}"));
    let hire_on = confirms.iter().find(|c| c["permission"] == "agents.hire").unwrap_or_else(|| panic!("{v}"));
    assert_eq!((hire_on["toggle"].as_str(), hire_on["action"].as_str()), (Some("agents_hire"), Some(CONFIRM_ACTION)));
    assert_eq!(hire_on["secretId"], json!(hire_gate::bound(handle, "agents_hire")));
}
