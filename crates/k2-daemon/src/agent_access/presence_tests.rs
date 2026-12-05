//! The loosening gate (`presence`): a person present for every loosening,
//! from every credential; one gate on every door that writes a switch; the
//! values read once, typed. Each test reaches its own guard.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{ConfirmAction, Direction, Proof as CardProof};
use serde_json::{json, Value};

use super::presence::{self, Credential, Loosening, Proof};
use super::tests::{assert_refused, body, code, hire_on, loosen_token, login, pair, seed, set_hire, setup, Ws};
use crate::cli_response::CliResponse;
use crate::permission::actions::{Answerer, Applied, Ctx};
use crate::sidecar_routes::{AgentCaller, Caller};

fn set(caller: Caller, b: Value) -> CliResponse {
    super::set_route(caller, None, b.to_string().as_bytes(), "loopback")
}

fn hire(ws: &Ws, extra: Value) -> Value {
    let mut b = json!({ "toggle": "agents_hire", "workspace": ws.handle, "value": true });
    if let (Some(o), Value::Object(e)) = (b.as_object_mut(), extra) {
        o.extend(e);
    }
    b
}

fn column(ws: &Ws, col: &str) -> Value {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row(&format!("SELECT {col} FROM projects WHERE id = ?1"), rusqlite::params![ws.id], |r| {
        let v: rusqlite::types::Value = r.get(0)?;
        Ok(match v {
            rusqlite::types::Value::Integer(i) => json!(i),
            rusqlite::types::Value::Text(t) => json!(t),
            _ => Value::Null,
        })
    })
    .expect("row")
}

// ── one test per credential ─────────────────────────────────────────

#[test]
fn the_owner_token_loosens_only_with_a_fresh_confirm() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pot");
    set_hire(&ws, false);
    let r = set(Caller::Owner, hire(&ws, json!({})));
    assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
    assert_eq!(body(&r)["error"]["action"], presence::CONFIRM_ACTION);
    assert_eq!(body(&r)["error"]["secretId"], format!("{}:agents_hire", ws.id));
    assert_eq!(hire_on(&ws), 0);
    // A confirm for another switch, or another person, doesn't count.
    let wrong = loosen_token(&ws, "agents_manage", "owner");
    assert_refused(&set(Caller::Owner, hire(&ws, json!({ "confirmToken": wrong }))), "403 Forbidden", presence::CONFIRM_REQUIRED);
    let someone = loosen_token(&ws, "agents_hire", "connect:someone");
    assert_refused(&set(Caller::Owner, hire(&ws, json!({ "confirmToken": someone }))), "403 Forbidden", presence::CONFIRM_REQUIRED);
    assert_eq!(hire_on(&ws), 0);
    let tok = loosen_token(&ws, "agents_hire", "owner");
    let r = set(Caller::Owner, hire(&ws, json!({ "confirmToken": tok.clone() })));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hire_on(&ws), 1);
    // Once: the same confirm again is spent.
    set_hire(&ws, false);
    assert_refused(&set(Caller::Owner, hire(&ws, json!({ "confirmToken": tok }))), "403 Forbidden", presence::CONFIRM_REQUIRED);
    assert_eq!(hire_on(&ws), 0);
    // OFF takes nothing.
    set_hire(&ws, true);
    let r = set(Caller::Owner, json!({ "toggle": "agents_hire", "workspace": ws.handle, "value": false }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

#[test]
fn a_desktop_login_loosens_only_with_a_fresh_confirm() {
    let _home = crate::test_support::TempHome::new();
    let admin = login("pdl", Role::Admin);
    let ws = seed("pdl");
    set_hire(&ws, false);
    let me = || Caller::Login { username: admin.clone() };
    assert_refused(&set(me(), hire(&ws, json!({}))), "403 Forbidden", presence::CONFIRM_REQUIRED);
    // The owner's confirm is not this login's.
    let owners = loosen_token(&ws, "agents_hire", "owner");
    assert_refused(&set(me(), hire(&ws, json!({ "confirmToken": owners }))), "403 Forbidden", presence::CONFIRM_REQUIRED);
    assert_eq!(hire_on(&ws), 0);
    let tok = loosen_token(&ws, "agents_hire", &format!("connect:{admin}"));
    let r = set(me(), hire(&ws, json!({ "confirmToken": tok })));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hire_on(&ws), 1);
}

#[test]
fn the_desktop_only_set_takes_a_confirm_from_the_owner_too() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pdo");
    for b in [
        json!({ "toggle": "vault_manage", "workspace": ws.handle, "value": true }),
        json!({ "toggle": "compute_manage", "workspace": ws.handle, "value": true }),
        json!({ "toggle": "fence", "workspace": ws.handle, "value": false }),
    ] {
        let r = set(Caller::Owner, b.clone());
        assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
    }
    assert_ne!(column(&ws, "agents_can_manage_vault"), json!(1));
}

#[test]
fn a_phone_loosens_only_with_a_signed_approval() {
    let _home = crate::test_support::TempHome::new();
    let owner = login("pph", Role::Owner);
    let (_, phone) = pair(&owner, "dev-pph");
    let ws = seed("pph");
    let act = Loosening::new(&ws.id, "agents_hire", None);
    let tok = loosen_token(&ws, "agents_hire", &format!("connect:{owner}"));
    for proof in [Proof::None, Proof::Confirm(&tok), Proof::Card { token: Some(&tok), request: "pr_x" }] {
        let r = presence::require_for_loosening(&Credential::Phone(phone.clone()), &act, proof).expect_err("phone");
        assert_eq!(code(&r), super::PHONE_ON);
    }
}

#[test]
fn passports_app_passes_and_unknown_tokens_never_loosen() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("ppa");
    set_hire(&ws, false);
    let tok = loosen_token(&ws, "agents_hire", "owner");
    let agent = Caller::Agent(AgentCaller { project_id: ws.id.clone(), map_key: None, args: Vec::new(), sandboxed: false });
    let shell = Caller::Shell { project_id: ws.id.clone() };
    for (who, caller) in [("agent passport", agent), ("shell passport", shell), ("App pass or API key", Caller::WrongCredential), ("no token", Caller::Invalid)] {
        let r = set(caller, hire(&ws, json!({ "confirmToken": tok.clone() })));
        assert_eq!(r.status, "403 Forbidden", "{who}: {}", r.body);
        assert_eq!(hire_on(&ws), 0, "{who}");
    }
    // The gate itself refuses them, whatever they bring.
    let act = Loosening::new(&ws.id, "agents_hire", None);
    let r = presence::require_for_loosening(&Credential::Other, &act, Proof::Confirm(&tok)).expect_err("other");
    assert_eq!(code(&r), presence::NOT_A_PERSON);
}

// ── M3: the value read once, typed ─────────────────────────────────

#[test]
fn a_value_that_is_not_exactly_on_or_off_is_refused_before_any_handler() {
    let s = setup();
    let owner = Caller::Login { username: s.owner.clone() };
    for b in [
        json!({ "toggle": "app_core", "workspace": s.ws.handle, "core": "db", "value": "on" }),
        json!({ "toggle": "app_core", "workspace": s.ws.handle, "cores": { "files": "on" } }),
        json!({ "toggle": "app_core", "workspace": s.ws.handle, "cores": "db" }),
        json!({ "toggle": "agents_hire", "workspace": s.ws.handle, "value": "true" }),
        json!({ "toggle": "agents_hire", "workspace": s.ws.handle, "value": 2 }),
        json!({ "toggle": "fence", "workspace": s.ws.handle, "value": "off" }),
    ] {
        for phone in [None, Some(s.phone.clone())] {
            let r = super::set_route(owner.clone(), phone.clone(), b.to_string().as_bytes(), "loopback");
            assert_refused(&r, "400 Bad Request", presence::BAD_VALUE);
        }
    }
    let cores = column(&s.ws, "app_cores");
    let cores = cores.as_str().unwrap_or("");
    assert!(!cores.contains("db") && !cores.contains("files"), "no core turned on: {cores}");
    assert_eq!(hire_on(&s.ws), 0);
}

#[test]
fn two_cores_on_at_once_take_two_requests() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("p2c");
    let r = set(Caller::Owner, json!({ "toggle": "app_core", "workspace": ws.handle, "cores": { "db": true, "files": true } }));
    assert_refused(&r, "400 Bad Request", "one_loosening_per_request");
}

// ── M2: every door ──────────────────────────────────────────────────

fn ws_path(ws: &Ws) -> String {
    format!("/tmp/aa-{}", ws.handle)
}

/// The door for `path`, called with an unproven loosening as the owner.
fn unproven(path: &str, ws: &Ws) -> CliResponse {
    let owner = Credential::OwnerToken;
    let ran = std::cell::Cell::new(false);
    let r = match path {
        super::SET => set(Caller::Owner, hire(ws, json!({}))),
        "/cli/workspace/set" => {
            let b = json!({ "project": ws_path(ws), "fields": { "db_agent_access": "write" } });
            presence::workspace_set_door(&owner, b.to_string().as_bytes(), || {
                ran.set(true);
                CliResponse::ok_json("{}".into())
            })
        }
        "/cli/mail-manage" => {
            let b = json!({ "project": ws_path(ws), "enable": 1 });
            presence::mail_manage_door(&owner, b.to_string().as_bytes(), || {
                ran.set(true);
                CliResponse::ok_json("{}".into())
            })
        }
        "/cli/mail/config/set" => {
            let b = json!({ "workspace": ws_path(ws), "agentSend": "on" });
            presence::mail_config_door(&owner, path, b.to_string().as_bytes(), || {
                ran.set(true);
                CliResponse::ok_json("{}".into())
            })
        }
        "/cli/settings/update" => {
            let _ = ws;
            presence::settings_masters_door(&owner, json!({ "dnsManageEnabled": true }).to_string().as_bytes(), |_| {
                ran.set(true);
                CliResponse::ok_json("{}".into())
            })
        }
        "/cli/db/create" => {
            let b = json!({ "project": ws_path(ws), "access": "write" });
            presence::db_create_door(&owner, b.to_string().as_bytes(), || {
                ran.set(true);
                CliResponse::ok_json("{}".into())
            })
        }
        "/cli/agents-manage-skin" => {
            let b = json!({ "project": ws_path(ws), "enable": 1 });
            presence::skin_build_door(&owner, b.to_string().as_bytes(), || {
                ran.set(true);
                CliResponse::ok_json("{}".into())
            })
        }
        "/cli/compute/agents/set" => {
            let b = json!({ "workspace": ws.handle, "value": true });
            match crate::compute_routes::agents_set(&crate::compute_routes::Who::Owner, b.to_string().as_bytes()) {
                Ok(v) => {
                    ran.set(true);
                    CliResponse::ok_json(v.to_string())
                }
                Err(r) => crate::compute_routes::refusal_response(&r),
            }
        }
        p if presence::is_query_door(p) => {
            let params: HashMap<String, String> = [("project".to_string(), ws_path(ws)), ("enable".to_string(), "1".to_string())].into_iter().collect();
            presence::query_door(&owner, p, &params)
        }
        other => panic!("{other} is a loosening door with no test: add it here"),
    };
    assert!(!ran.get(), "{path}: the write ran without the person present");
    r
}

#[test]
fn every_door_refuses_a_loosening_without_the_person_present() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pdr");
    for path in presence::DOORS.iter().filter(|p| !super::hire_gate::is_door(p)) {
        let r = unproven(path, &ws);
        assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
        // Every door is a POST row in the route policy.
        assert!(crate::routes::route_policy::lookup(path).is_some_and(|r| r.post.is_some()), "{path} is not a POST route");
    }
    assert!(!crate::first_run_grants::switch_on(&ws.id, "compute"), "compute stays off");
    for col in ["db_agent_access", "dns_manage_enabled", "allow_remote_instruct", "agents_can_create_connections", "mail_manage_enabled"] {
        assert_ne!(column(&ws, col), json!("write"), "{col}");
        assert_ne!(column(&ws, col), json!(1), "{col}");
    }
    // A person's hire or setup step: the agent is made with the switch off.
    let hire_doors: Vec<&str> = presence::DOORS.iter().copied().filter(|p| super::hire_gate::is_door(p)).collect();
    assert_eq!(hire_doors.len(), 3, "{hire_doors:?}");
    for path in hire_doors {
        super::hire_gate_tests::leaves_off(path);
    }
}

#[test]
fn the_route_doors_write_with_a_confirm_and_read_enable_strictly() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("prd");
    let owner = Credential::OwnerToken;
    for (path, toggle, col) in [
        ("/cli/dns-manage", "dns_manage", "dns_manage_enabled"),
        ("/cli/remote-instruct", "remote_instruct", "allow_remote_instruct"),
        ("/cli/agents-create-connections", "create_connections", "agents_can_create_connections"),
    ] {
        let mut params: HashMap<String, String> = [("project".to_string(), ws_path(&ws)), ("enable".to_string(), "on".to_string())].into_iter().collect();
        assert_refused(&presence::query_door(&owner, path, &params), "400 Bad Request", presence::BAD_VALUE);
        params.insert("enable".into(), "1".into());
        params.insert("confirmToken".into(), loosen_token(&ws, toggle, "owner"));
        let r = presence::query_door(&owner, path, &params);
        assert_eq!(r.status, "200 OK", "{path}: {}", r.body);
        assert_eq!(column(&ws, col), json!(1), "{path}");
        // OFF takes nothing.
        let off: HashMap<String, String> = [("project".to_string(), ws_path(&ws)), ("enable".to_string(), "0".to_string())].into_iter().collect();
        assert_eq!(presence::query_door(&owner, path, &off).status, "200 OK", "{path}");
    }
}

#[test]
fn workspace_set_reads_each_agent_switch_once() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pws");
    let owner = Credential::OwnerToken;
    let ok = || CliResponse::ok_json("{}".into());
    let door = |b: Value| presence::workspace_set_door(&owner, b.to_string().as_bytes(), ok);
    assert_refused(&door(json!({ "project": ws_path(&ws), "fields": { "dns_manage_enabled": "yes" } })), "400 Bad Request", presence::BAD_VALUE);
    assert_refused(&door(json!({ "project": ws_path(&ws), "fields": { "db_agent_access": "owner" } })), "400 Bad Request", presence::BAD_VALUE);
    assert_refused(&door(json!({ "project": ws_path(&ws), "fields": { "mail_agent_send": true } })), "400 Bad Request", presence::BAD_VALUE);
    assert_refused(
        &door(json!({ "project": ws_path(&ws), "fields": { "dns_manage_enabled": 1, "allow_remote_instruct": 1 } })),
        "400 Bad Request",
        "one_loosening_per_request",
    );
    // OFF and other fields pass; ON with a confirm passes.
    assert_eq!(door(json!({ "project": ws_path(&ws), "fields": { "db_agent_access": "off", "pinned": 1 } })).status, "200 OK");
    let tok = loosen_token(&ws, "db_agent_create", "owner");
    assert_eq!(door(json!({ "project": ws_path(&ws), "fields": { "db_agent_access": "write" }, "confirmToken": tok })).status, "200 OK");
    // A phone gets the signed-approval refusal.
    let owner_login = login("pwsp", Role::Owner);
    let (_, phone) = pair(&owner_login, "dev-pws");
    let r = presence::workspace_set_door(&Credential::Phone(phone), json!({ "project": ws_path(&ws), "fields": { "api_skip_permissions": "1" } }).to_string().as_bytes(), ok);
    assert_refused(&r, "403 Forbidden", super::PHONE_ON);
}

#[test]
fn every_workspace_set_agent_switch_is_read_by_the_door() {
    let mut have: Vec<&str> = presence::WORKSPACE_SET_SWITCHES.iter().map(|(f, _)| *f).collect();
    let mut want: Vec<&str> = crate::workspace_routes::AGENT_SWITCH_FIELDS.to_vec();
    have.sort_unstable();
    want.sort_unstable();
    assert_eq!(have, want, "a new agent switch field on /cli/workspace/set needs its value rule in presence::WORKSPACE_SET_SWITCHES");
}

/// The toggles `/cli/agent-access/set` takes, from its own refusal.
fn set_toggles() -> Vec<String> {
    let r = crate::sidecar_routes::handle(super::SET, Caller::Owner, br#"{"toggle":"no-such-toggle","value":false}"#, &HashMap::new(), "test");
    let hint = body(&r)["error"]["hint"].as_str().expect("hint").to_string();
    let mut out: Vec<String> = hint.split('\'').skip(1).step_by(2).map(str::to_string).collect();
    out.extend(["apps_manage".to_string(), "apps_open".to_string()]);
    out.extend(super::ROUTE_TOGGLES.iter().map(|t| t.to_string()));
    out
}

#[test]
fn every_set_toggle_turning_on_needs_the_person_present() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pall");
    let toggles = set_toggles();
    assert!(toggles.len() > 20, "{toggles:?}");
    for t in toggles {
        let b = match t.as_str() {
            "fence" => json!({ "toggle": t, "workspace": ws.handle, "value": false }),
            "app_core" => json!({ "toggle": t, "workspace": ws.handle, "core": "db", "value": true }),
            _ => json!({ "toggle": t, "workspace": ws.handle, "value": true }),
        };
        let r = set(Caller::Owner, b);
        assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
    }
}

#[test]
fn every_permission_card_that_loosens_takes_the_confirm_and_keeps_the_desktop_only_set() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pcard");
    let mut n = 0;
    let mut desktop_only_cards: Vec<&str> = Vec::new();
    // Every standing card that turns an agent switch on: the switches and
    // "Let this agent add connections".
    let cards = crate::permission::actions::switches::actions().into_iter().chain(crate::permission::actions::connections::actions());
    for r in cards {
        if r.spec.direction != Direction::Loosen || r.spec.grant != k2_core::permission::catalog::Grant::Standing {
            continue;
        }
        n += 1;
        // Rosson 2026-12-05: no person-present step on the cards added in
        // 0.47.0; the Owner's or an Admin's role decides (remote.instruct).
        if r.spec.id == "remote.instruct" {
            assert_eq!(r.spec.proof, CardProof::Click, "{}", r.spec.id);
            continue;
        }
        assert_eq!(r.spec.proof, CardProof::SettingsConfirm { action: ConfirmAction::AgentAccessOn }, "{}", r.spec.id);
        let mut params = serde_json::Map::new();
        params.insert("core".into(), json!("db"));
        params.insert("mode".into(), json!("approval"));
        let ctx = Ctx { workspace_id: ws.id.clone(), workspace_handle: ws.handle.clone(), params };
        match (r.apply)(&ctx, &Answerer::OwnerToken, None) {
            Applied::Refused { code, .. } => assert!(code == presence::CONFIRM_REQUIRED || code == super::DESKTOP_ONLY, "{}: {code}", r.spec.id),
            Applied::Done { .. } => panic!("{}: a card turned a switch on with nobody present", r.spec.id),
        }
        // A card never loosens the desktop-only set, confirm or not
        // (vault_manage, compute_manage, compute_operate).
        let gate = crate::permission::actions::switches::gate_toggle_of(r.spec.id);
        if gate.is_some_and(|t| super::desktop_only(t, true)) {
            desktop_only_cards.push(r.spec.id);
            match (r.apply)(&ctx, &Answerer::OwnerToken, Some("any-token")) {
                Applied::Refused { code, .. } => assert_eq!(code, super::DESKTOP_ONLY, "{}", r.spec.id),
                Applied::Done { .. } => panic!("{}: applied", r.spec.id),
            }
        }
    }
    assert!(n >= 21, "only {n} loosening cards");
    desktop_only_cards.sort_unstable();
    assert_eq!(desktop_only_cards, ["compute.manage", "compute.operate", "vault.manage"], "the desktop-only cards");
    assert_ne!(column(&ws, "agents_can_manage_vault"), json!(1));
    assert_ne!(column(&ws, "agents_can_operate_compute"), json!(1));
    assert_ne!(column(&ws, "agents_can_create_connections"), json!(1));
}

#[test]
fn the_confirm_sheet_names_the_switch_and_agent_from_the_servers_records() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("psheet");
    let bound = Loosening::new(&ws.id, "agents_hire", None).bound();
    let r = presence::confirm_reason(presence::CONFIRM_ACTION, Some(&bound)).expect("ours").expect("known");
    assert_eq!(r, format!("turn on \"Let this agent hire agents\" for {}", ws.handle));
    assert!(presence::confirm_reason(presence::CONFIRM_ACTION, Some("no-such-ws:agents_hire")).expect("ours").is_err());
    assert!(presence::confirm_reason("reveal", Some(&bound)).is_none());
    let owner = login("psh", Role::Owner);
    pair(&owner, "dev-psh");
    let r = presence::confirm_reason(super::keys::ENROL_CONFIRM, Some(&format!("{owner}:dev-psh"))).expect("ours").expect("paired");
    assert!(r.contains("Test phone"), "{r}");
    assert!(presence::confirm_reason(super::keys::ENROL_CONFIRM, Some(&format!("{owner}:dev-none"))).expect("ours").is_err());
}

/// A confirm given on the owner's phone (the vault's phone card, method
/// `phone`) never turns a switch on, from any door: the phone card is never
/// offered for `agent-access-on` (nor for enrolling approver keys), and a
/// token with that method, if one existed, is refused by the gate: for a
/// switch, a desktop-only switch, a batch and a card's Allow. The same
/// token minted by the vault password goes through.
#[test]
fn a_confirm_given_on_a_phone_never_turns_a_switch_on() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pphone");
    set_hire(&ws, false);
    use crate::vault_routes::phone;
    assert!(!phone::eligible(presence::CONFIRM_ACTION), "no phone card for agent-access-on");
    assert!(!phone::eligible(super::keys::ENROL_CONFIRM), "no phone card for enrolling approver keys");
    assert!(phone::eligible("reveal"), "the phone card still covers the owner's other confirms");
    assert_eq!(presence::PHONE_CONFIRM_METHOD, phone::METHOD);
    let vault = crate::vault::ensure_test_vault();
    let mint = |bound: &str, method: &str| vault.confirm.mint(presence::CONFIRM_ACTION, Some(bound), "owner", method);
    // One switch, and a desktop-only one.
    for t in ["agents_hire", "compute_operate"] {
        let tok = mint(&Loosening::new(&ws.id, t, None).bound(), phone::METHOD);
        let r = set(Caller::Owner, json!({ "toggle": t, "workspace": ws.handle, "value": true, "confirmToken": tok }));
        assert_refused(&r, "403 Forbidden", super::PHONE_ON);
    }
    assert_eq!(hire_on(&ws), 0);
    assert_ne!(column(&ws, "agents_can_operate_compute"), json!(1));
    // A batch.
    let list = vec!["agents_hire".to_string(), "agents_manage".to_string()];
    let tok = mint(&super::batch::bound(&ws.id, &list), phone::METHOD);
    let r = set(Caller::Owner, json!({ "workspace": ws.handle, "toggles": list, "value": true, "confirmToken": tok }));
    assert_refused(&r, "403 Forbidden", super::PHONE_ON);
    assert_eq!(hire_on(&ws), 0);
    // A card's Allow, bound to its request.
    let tok = mint("pr_phonecard", phone::METHOD);
    let r = presence::require_for_loosening(&Credential::OwnerToken, &Loosening::new(&ws.id, "agents_hire", None), Proof::Card { token: Some(&tok), request: "pr_phonecard" })
        .expect_err("a phone confirm on a card");
    assert_refused(&r, "403 Forbidden", super::PHONE_ON);
    // The vault password's confirm for the same change goes through.
    let tok = mint(&Loosening::new(&ws.id, "agents_hire", None).bound(), "vault-password");
    let r = set(Caller::Owner, hire(&ws, json!({ "confirmToken": tok })));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hire_on(&ws), 1);
}

/// The server-wide masters on `/cli/settings/update` (0.46.20): raising one
/// (it gives that power to every agent) takes the person present, bound to
/// `server:<key>`, one per request; a paired phone is refused (desktop
/// only); lowering one, one already on and every other key need nothing.
#[test]
fn a_server_wide_master_goes_on_only_with_the_person_present() {
    let _home = crate::test_support::TempHome::new();
    use crate::settings_routes::{handle_settings_update_as, SettingsActor};
    let update = |cred: &Credential, b: Value| {
        presence::settings_masters_door(cred, b.to_string().as_bytes(), |clean| {
            assert!(!String::from_utf8_lossy(clean).contains("confirmToken"), "the confirm is never a setting");
            handle_settings_update_as(clean, SettingsActor::Owner, "owner-token")
        })
    };
    let mint = |key: &str, method: &str| crate::vault::ensure_test_vault().confirm.mint(presence::CONFIRM_ACTION, Some(&format!("server:{key}")), "owner", method);
    let now = || k2_core::app_settings::load();
    for key in presence::MASTERS {
        let on = if *key == "mailAgentSend" { json!("on") } else { json!(true) };
        let off = if *key == "mailAgentSend" { json!("off") } else { json!(false) };
        // Without the confirm: refused, nothing written.
        let r = update(&Credential::OwnerToken, json!({ (*key): on }));
        assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
        assert_eq!(body(&r)["error"]["secretId"], json!(format!("server:{key}")), "{key}");
        // A paired phone: the desktop only, confirm or not.
        let phone = super::Phone { username: "own".into(), session_id: "s".into(), device_id: "d".into() };
        let r = update(&Credential::Phone(phone), json!({ (*key): on, "confirmToken": mint(key, "vault-password") }));
        assert_refused(&r, "403 Forbidden", super::DESKTOP_ONLY);
        // A confirm given on a phone card: refused too.
        let r = update(&Credential::OwnerToken, json!({ (*key): on, "confirmToken": mint(key, "phone") }));
        assert_refused(&r, "403 Forbidden", super::PHONE_ON);
        // With the person's confirm: on.
        let r = update(&Credential::OwnerToken, json!({ (*key): on, "confirmToken": mint(key, "vault-password") }));
        assert_eq!(r.status, "200 OK", "{key}: {}", r.body);
        // Already on, and off: nothing asked.
        let r = update(&Credential::OwnerToken, json!({ (*key): on }));
        assert_eq!(r.status, "200 OK", "{key} again: {}", r.body);
        let r = update(&Credential::OwnerToken, json!({ (*key): off }));
        assert_eq!(r.status, "200 OK", "{key} off: {}", r.body);
    }
    let s = now();
    assert!(!s.dns_manage_enabled && !s.agents_can_create_connections && !s.allow_remote_instruct && s.mail_agent_send == "off");
    // approval -> on is a raise too; two masters at once: one per request.
    let r = update(&Credential::OwnerToken, json!({ "mailAgentSend": "approval", "confirmToken": mint("mailAgentSend", "vault-password") }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_refused(&update(&Credential::OwnerToken, json!({ "mailAgentSend": "on" })), "403 Forbidden", presence::CONFIRM_REQUIRED);
    let r = update(&Credential::OwnerToken, json!({ "dnsManageEnabled": true, "allowRemoteInstruct": true }));
    assert_refused(&r, "400 Bad Request", "one_loosening_per_request");
    assert_refused(&update(&Credential::OwnerToken, json!({ "dnsManageEnabled": "yes" })), "400 Bad Request", presence::BAD_VALUE);
    // An agent never.
    assert_refused(&update(&Credential::Other, json!({ "dnsManageEnabled": true })), "403 Forbidden", presence::NOT_A_PERSON);
    // The confirm sheet names the master.
    let words = presence::confirm_reason(presence::CONFIRM_ACTION, Some("server:dnsManageEnabled")).expect("ours").expect("words");
    assert_eq!(words, "turn on \"Let agents manage DNS (every agent on this server)\" for every agent on this server");
    assert!(!now().dns_manage_enabled);
}

/// The server-wide default for agent email is also written by
/// `/cli/mail/config/set {defaults: {agentSend}}`: raising it takes the
/// same door as the master on `/cli/settings/update` (the person present,
/// bound to `server:mailAgentSend`; a paired phone refused), lowering it
/// needs nothing, and it never rides with one agent's raise.
#[test]
fn the_mail_default_takes_the_masters_door_on_the_mail_route_too() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pmaild");
    let ran = std::cell::Cell::new(0);
    let call = |cred: &Credential, b: Value| {
        presence::mail_config_door(cred, "/cli/mail/config/set", b.to_string().as_bytes(), || {
            ran.set(ran.get() + 1);
            CliResponse::ok_json("{}".into())
        })
    };
    let mint = |method: &str| crate::vault::ensure_test_vault().confirm.mint(presence::CONFIRM_ACTION, Some("server:mailAgentSend"), "owner", method);
    for mode in ["approval", "on"] {
        let r = call(&Credential::OwnerToken, json!({ "defaults": { "agentSend": mode } }));
        assert_refused(&r, "403 Forbidden", presence::CONFIRM_REQUIRED);
        assert_eq!(body(&r)["error"]["secretId"], json!("server:mailAgentSend"));
        let phone = super::Phone { username: "own".into(), session_id: "s".into(), device_id: "d".into() };
        assert_refused(&call(&Credential::Phone(phone), json!({ "defaults": { "agentSend": mode }, "confirmToken": mint("vault-password") })), "403 Forbidden", super::DESKTOP_ONLY);
        assert_refused(&call(&Credential::OwnerToken, json!({ "defaults": { "agentSend": mode }, "confirmToken": mint("phone") })), "403 Forbidden", super::PHONE_ON);
    }
    assert_eq!(ran.get(), 0, "nothing ran without the person present");
    let r = call(&Credential::OwnerToken, json!({ "defaults": { "agentSend": "on" }, "confirmToken": mint("vault-password") }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(call(&Credential::OwnerToken, json!({ "defaults": { "agentSend": "off", "quotaBytes": 0 } })).status, "200 OK");
    assert_eq!(ran.get(), 2);
    let both = json!({ "defaults": { "agentSend": "on" }, "workspace": ws.handle, "agentSend": "on" });
    assert_refused(&call(&Credential::OwnerToken, both), "400 Bad Request", "one_loosening_per_request");
    assert_refused(&call(&Credential::OwnerToken, json!({ "defaults": { "agentSend": "always" } })), "400 Bad Request", presence::BAD_VALUE);
    assert_refused(&call(&Credential::Other, json!({ "defaults": { "agentSend": "on" } })), "403 Forbidden", presence::NOT_A_PERSON);
}
