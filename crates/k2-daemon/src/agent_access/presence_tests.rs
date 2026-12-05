//! The loosening gate (`presence`) since 0.47.0 (Rosson 12-05): a person's
//! role decides, not whether they are present. The owner token, an Owner
//! or Admin login and that login's paired phone turn an agent's switches
//! on with a click (each door's own floor still applies); an agent's or a
//! shell's passport, an App pass or an unknown token never does. The values
//! are still read once, typed. Each test reaches its own guard.
//!
//! Bite: put the 0.46.20 presence step back in `presence::gate` (refuse a
//! person without a confirm) → `owners_and_admins_turn_switches_on_with_a_click`,
//! `a_paired_phone_turns_a_switch_on_by_role`,
//! `the_former_desktop_only_set_goes_on_by_role`,
//! `every_door_writes_for_a_person_with_no_confirm` and
//! `a_server_wide_master_goes_on_by_role_from_any_client` fail.

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Direction, Proof as CardProof};
use serde_json::{json, Value};

use super::presence::{self, Credential, Loosening, Proof};
use super::tests::{assert_refused, hire_on, login, pair, seed, set_hire, setup, Ws};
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

fn ws_path(ws: &Ws) -> String {
    format!("/tmp/aa-{}", ws.handle)
}

// ── the gate itself ─────────────────────────────────────────────────

#[test]
fn the_gate_passes_people_by_role_and_refuses_everything_else() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pgate");
    let owner = login("pgo", Role::Owner);
    let (_, phone) = pair(&owner, "dev-pgate");
    let act = Loosening::new(&ws.id, "agents_hire", None);
    for cred in [Credential::OwnerToken, Credential::Login { username: owner.clone() }, Credential::Phone(phone)] {
        let how = presence::require_for_loosening(&cred, &act, Proof::None).unwrap_or_else(|r| panic!("{cred:?}: {}", r.body));
        assert_eq!(how, presence::ROLE, "{cred:?}");
        // A card's answer, with no token: the same.
        presence::require_for_loosening(&cred, &act, Proof::Card { token: None, request: "pr_x" }).unwrap_or_else(|r| panic!("{cred:?} card: {}", r.body));
    }
    let r = presence::require_for_loosening(&Credential::Other, &act, Proof::None).expect_err("not a person");
    assert_refused(&r, "403 Forbidden", presence::NOT_A_PERSON);
}

// ── one test per credential ─────────────────────────────────────────

#[test]
fn owners_and_admins_turn_switches_on_with_a_click() {
    let _home = crate::test_support::TempHome::new();
    let admin = login("pad", Role::Admin);
    let owner = login("pow", Role::Owner);
    for caller in [Caller::Owner, Caller::Login { username: owner }, Caller::Login { username: admin }] {
        let ws = seed("pclick");
        set_hire(&ws, false);
        let r = set(caller.clone(), hire(&ws, json!({})));
        assert_eq!(r.status, "200 OK", "{caller:?}: {}", r.body);
        assert_eq!(hire_on(&ws), 1, "{caller:?}");
        // A confirm token an older client sends is ignored.
        set_hire(&ws, false);
        let r = set(caller.clone(), hire(&ws, json!({ "confirmToken": "k2vc_from_an_older_client" })));
        assert_eq!(r.status, "200 OK", "{caller:?} with an old token: {}", r.body);
        assert_eq!(hire_on(&ws), 1);
        // OFF, as always, takes nothing.
        let r = set(caller.clone(), json!({ "toggle": "agents_hire", "workspace": ws.handle, "value": false }));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        assert_eq!(hire_on(&ws), 0);
    }
}

#[test]
fn a_member_below_the_floor_is_refused() {
    let _home = crate::test_support::TempHome::new();
    let member = login("pmem", Role::Member);
    let ws = seed("pmem");
    set_hire(&ws, false);
    // The dispatcher's floor for the route is Admin…
    let row = crate::routes::route_policy::lookup("/cli/agent-access/set").expect("a policy row");
    let floor = row.post.expect("a POST floor");
    assert!(!floor.admits(Role::Member) && floor.admits(Role::Admin), "/cli/agent-access/set is Admin and above");
    // …and the gate checks the role again. Bite: let any login through the
    // gate and the Member's raise lands.
    let r = set(Caller::Login { username: member }, hire(&ws, json!({})));
    assert_eq!(r.status, "403 Forbidden", "a Member is below the floor: {}", r.body);
    assert!(r.body.contains(presence::BELOW_THE_FLOOR), "{}", r.body);
    assert_eq!(hire_on(&ws), 0);
}

#[test]
fn a_paired_phone_turns_a_switch_on_by_role() {
    let _home = crate::test_support::TempHome::new();
    let owner = login("pph", Role::Owner);
    let (_, phone) = pair(&owner, "dev-pph");
    let ws = seed("pph");
    set_hire(&ws, false);
    let r = super::set_route(Caller::Login { username: owner }, Some(phone), hire(&ws, json!({})).to_string().as_bytes(), "phone");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(hire_on(&ws), 1);
}

#[test]
fn the_former_desktop_only_set_goes_on_by_role() {
    let _home = crate::test_support::TempHome::new();
    let owner = login("pdo", Role::Owner);
    let (_, phone) = pair(&owner, "dev-pdo");
    let ws = seed("pdo");
    let r = set(Caller::Owner, json!({ "toggle": "vault_manage", "workspace": ws.handle, "value": true }));
    assert_eq!(r.status, "200 OK", "vault_manage from the owner token: {}", r.body);
    assert_eq!(column(&ws, "agents_can_manage_vault"), json!(1));
    // From the owner's paired phone too: no desktop-only set any more.
    let act = Loosening::new(&ws.id, "compute_operate", None);
    presence::require_for_loosening(&Credential::Phone(phone), &act, Proof::None).unwrap_or_else(|r| panic!("{}", r.body));
}

#[test]
fn passports_app_passes_and_unknown_tokens_never_loosen() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("ppa");
    set_hire(&ws, false);
    let agent = Caller::Agent(AgentCaller { project_id: ws.id.clone(), map_key: None, args: Vec::new(), sandboxed: false });
    let shell = Caller::Shell { project_id: ws.id.clone() };
    for (who, caller) in [("agent passport", agent), ("shell passport", shell), ("App pass or API key", Caller::WrongCredential), ("no token", Caller::Invalid)] {
        let r = set(caller, hire(&ws, json!({})));
        assert_eq!(r.status, "403 Forbidden", "{who}: {}", r.body);
        assert_eq!(hire_on(&ws), 0, "{who}");
    }
}

// ── the value read once, typed ──────────────────────────────────────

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

#[test]
fn every_workspace_set_agent_switch_is_read_by_the_door() {
    let mut have: Vec<&str> = presence::WORKSPACE_SET_SWITCHES.iter().map(|(f, _)| *f).collect();
    let mut want: Vec<&str> = crate::workspace_routes::AGENT_SWITCH_FIELDS.to_vec();
    have.sort_unstable();
    want.sort_unstable();
    assert_eq!(have, want, "a new agent switch field on /cli/workspace/set needs its value rule in presence::WORKSPACE_SET_SWITCHES");
}

#[test]
fn workspace_set_reads_each_agent_switch_once_and_writes_for_a_person() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pws");
    let owner = Credential::OwnerToken;
    let ok = || CliResponse::ok_json("{}".into());
    let door = |b: Value| presence::workspace_set_door(&owner, b.to_string().as_bytes(), ok);
    assert_refused(&door(json!({ "project": ws_path(&ws), "fields": { "dns_manage_enabled": "yes" } })), "400 Bad Request", presence::BAD_VALUE);
    assert_refused(&door(json!({ "project": ws_path(&ws), "fields": { "db_agent_access": "owner" } })), "400 Bad Request", presence::BAD_VALUE);
    assert_refused(&door(json!({ "project": ws_path(&ws), "fields": { "mail_agent_send": true } })), "400 Bad Request", presence::BAD_VALUE);
    // ON with no confirm passes for a person, from a phone too.
    assert_eq!(door(json!({ "project": ws_path(&ws), "fields": { "db_agent_access": "write" } })).status, "200 OK");
    let owner_login = login("pwsp", Role::Owner);
    let (_, phone) = pair(&owner_login, "dev-pws");
    let r = presence::workspace_set_door(&Credential::Phone(phone), json!({ "project": ws_path(&ws), "fields": { "api_skip_permissions": "1" } }).to_string().as_bytes(), ok);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    // An agent never.
    let r = presence::workspace_set_door(&Credential::Other, json!({ "project": ws_path(&ws), "fields": { "api_skip_permissions": "1" } }).to_string().as_bytes(), ok);
    assert_refused(&r, "403 Forbidden", presence::NOT_A_PERSON);
}

// ── every door ──────────────────────────────────────────────────────

/// The door for `path`, called with a loosening as `cred`: did the write run?
fn through(path: &str, ws: &Ws, cred: &Credential) -> (CliResponse, bool) {
    let ran = std::cell::Cell::new(false);
    let ok = || {
        ran.set(true);
        CliResponse::ok_json("{}".into())
    };
    let r = match path {
        "/cli/workspace/set" => presence::workspace_set_door(cred, json!({ "project": ws_path(ws), "fields": { "db_agent_access": "write" } }).to_string().as_bytes(), ok),
        "/cli/mail-manage" => presence::mail_manage_door(cred, json!({ "project": ws_path(ws), "enable": 1 }).to_string().as_bytes(), ok),
        "/cli/mail/config/set" => presence::mail_config_door(cred, path, json!({ "workspace": ws_path(ws), "agentSend": "on" }).to_string().as_bytes(), ok),
        "/cli/db/create" => presence::db_create_door(cred, json!({ "project": ws_path(ws), "access": "write" }).to_string().as_bytes(), ok),
        "/cli/agents-manage-skin" => presence::skin_build_door(cred, json!({ "project": ws_path(ws), "enable": 1 }).to_string().as_bytes(), ok),
        other => panic!("{other}: no door here"),
    };
    (r, ran.get())
}

#[test]
fn every_door_writes_for_a_person_with_no_confirm() {
    let _home = crate::test_support::TempHome::new();
    let ws = seed("pdoor");
    for path in ["/cli/workspace/set", "/cli/mail-manage", "/cli/mail/config/set", "/cli/db/create", "/cli/agents-manage-skin"] {
        let (r, ran) = through(path, &ws, &Credential::OwnerToken);
        assert!(ran, "{path}: the owner's write didn't run: {}", r.body);
        let (r, ran) = through(path, &ws, &Credential::Other);
        assert!(!ran, "{path}: an agent's write ran");
        assert_refused(&r, "403 Forbidden", presence::NOT_A_PERSON);
    }
}

/// Every standing card that turns an agent switch on (the switches and
/// "Let this agent add connections") is a click card again, and its Allow
/// from a person turns the switch on with no token (the former desktop-only
/// cards included).
#[test]
fn every_permission_card_that_turns_a_switch_on_is_a_click_card() {
    let _home = crate::test_support::TempHome::new();
    let mut n = 0;
    let cards = crate::permission::actions::switches::actions().into_iter().chain(crate::permission::actions::connections::actions());
    for r in cards {
        if r.spec.direction != Direction::Loosen || r.spec.grant != k2_core::permission::catalog::Grant::Standing {
            continue;
        }
        n += 1;
        assert_eq!(r.spec.proof, CardProof::Click, "{}: a switch card is a click card since 0.47.0", r.spec.id);
    }
    assert!(n >= 21, "only {n} loosening cards");
    // The former desktop-only cards: Allow turns them on, no token.
    for (id, col) in [("vault.manage", "agents_can_manage_vault"), ("compute.operate", "agents_can_operate_compute")] {
        let ws = seed("pcard");
        let r = crate::permission::actions::switches::actions().into_iter().find(|r| r.spec.id == id).unwrap_or_else(|| panic!("no {id} card"));
        let ctx = Ctx { workspace_id: ws.id.clone(), workspace_handle: ws.handle.clone(), params: serde_json::Map::new() };
        match (r.apply)(&ctx, &Answerer::OwnerToken, None) {
            Applied::Done { .. } => {}
            Applied::Refused { code, message } => panic!("{id}: refused {code}: {message}"),
        }
        assert_eq!(column(&ws, col), json!(1), "{id}");
    }
}

#[test]
fn a_server_wide_master_goes_on_by_role_from_any_client() {
    let _home = crate::test_support::TempHome::new();
    use crate::settings_routes::{handle_settings_update_as, SettingsActor};
    let update = |cred: &Credential, b: Value| {
        presence::settings_masters_door(cred, b.to_string().as_bytes(), |clean| {
            assert!(!String::from_utf8_lossy(clean).contains("confirmToken"), "the confirm is never a setting");
            handle_settings_update_as(clean, SettingsActor::Owner, "owner-token")
        })
    };
    let phone = super::Phone { username: login("own", Role::Owner), session_id: "s".into(), device_id: "d".into() };
    let member_phone = super::Phone { username: login("mem", Role::Member), session_id: "s".into(), device_id: "d".into() };
    for key in presence::MASTERS {
        let on = if *key == "mailAgentSend" { json!("on") } else { json!(true) };
        let off = if *key == "mailAgentSend" { json!("off") } else { json!(false) };
        for cred in [Credential::OwnerToken, Credential::Phone(phone.clone())] {
            let r = update(&cred, json!({ (*key): on }));
            assert_eq!(r.status, "200 OK", "{key} as {cred:?}: {}", r.body);
            let r = update(&cred, json!({ (*key): off }));
            assert_eq!(r.status, "200 OK", "{key} off: {}", r.body);
        }
        // An agent never, and a Member's phone is below the floor.
        let r = update(&Credential::Other, json!({ (*key): on }));
        assert_refused(&r, "403 Forbidden", presence::NOT_A_PERSON);
        let r = update(&Credential::Phone(member_phone.clone()), json!({ (*key): on }));
        assert_refused(&r, "403 Forbidden", presence::BELOW_THE_FLOOR);
    }
    let r = update(&Credential::OwnerToken, json!({ "dnsManageEnabled": true, "allowRemoteInstruct": true }));
    assert_refused(&r, "400 Bad Request", "one_loosening_per_request");
    assert_refused(&update(&Credential::OwnerToken, json!({ "dnsManageEnabled": "yes" })), "400 Bad Request", presence::BAD_VALUE);
}
