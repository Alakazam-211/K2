//! N6's first owner cards (0.47.1) on the real routes: the agent's refusal
//! ends with its `Ask with:` line (the walls map), the printed request makes
//! a card through `/cli/permission/request`, a person answers through
//! `POST /cli/thread/answer`, Allow runs the step once as them and Deny
//! changes nothing. The root helper is a stub (no root call); no real
//! vault, keychain or `~/.k2` is touched.

use std::collections::HashMap;

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Direction, Floor, Grant, Proof};
use k2_core::permission::request::RequestState;
use serde_json::{json, Value};

use super::super::held::tests::{answer_as, ask, ask_ok, below_floor, card_of, id_of, last_turn, login, row, seed, view, Ws};
use super::{API_KEY, KERNEL, PRINCIPAL, PRINCIPAL_NOT_YOU};
use crate::agent_isolation_kernel::{Host, CARD_HOST};

/// What the agent's refused call teaches (the walls map, as on the wire).
fn teach(method: &str, path: &str, body: Value, response: Value, ws: &Ws) -> Option<Value> {
    let params = HashMap::new();
    let req = crate::permission::walls::Refused {
        status: 403,
        method,
        path,
        params: &params,
        body: Some(&body),
        response: &response,
        workspace_id: &ws.id,
    };
    crate::permission::walls::permission_for(&req)
}

fn ask_line(action: &str, args: &str) -> String {
    format!("{} permission request {action}{args} --why \"<what you need it for>\"", k2_core::brand::CLI_NAME)
}

// ── a stub root helper for the kernel checks ────────────────────────

struct Helper {
    available: bool,
}

fn st(on: bool, loaded: bool) -> Value {
    json!({ "ok": true, "available": true, "on": on, "loaded": loaded, "enrolled": 0, "disagreements": 0, "inbound": 0, "pastEnd": 0, "at": 1_800_000_000u64, "testPassedAt": 1_800_000_000u64, "ownerOff": false })
}

impl Host for Helper {
    fn helper_ok(&self) -> Result<(), String> {
        if self.available {
            Ok(())
        } else {
            Err("the root helper here is below protocol 23".into())
        }
    }
    fn badge(&self, verb: &str) -> Result<Value, String> {
        Ok(match verb {
            "status" | "disable" => st(false, false),
            "enable" => st(true, false),
            _ => st(true, true),
        })
    }
    fn badge_args(&self, args: &[&str], _stdin: Option<&[u8]>) -> Result<Value, String> {
        self.badge(args.first().copied().unwrap_or(""))
    }
    fn scopes_on(&self) -> bool {
        true
    }
    fn layout(&self) -> Option<Value> {
        None
    }
    fn fenced_agents(&self) -> bool {
        false
    }
    fn owner_notice(&self, _title: &str, _body: &str) {}
}

/// The stub helper on this thread; restored on drop.
struct OnHelper;
impl OnHelper {
    fn set(available: bool) -> OnHelper {
        CARD_HOST.with(|h| *h.borrow_mut() = Some(Box::new(Helper { available })));
        OnHelper
    }
}
impl Drop for OnHelper {
    fn drop(&mut self) {
        CARD_HOST.with(|h| *h.borrow_mut() = None);
    }
}

// ── the registry ────────────────────────────────────────────────────

#[test]
fn the_three_cards_are_registered_with_their_floors_and_proofs() {
    let _db = k2_core::db::scoped_for_test();
    let rows = [
        (KERNEL, Floor::Owner, Direction::Tighten, Grant::Standing),
        (PRINCIPAL, Floor::Admin, Direction::Loosen, Grant::OneTime),
        (API_KEY, Floor::Owner, Direction::Loosen, Grant::Standing),
    ];
    for (id, floor, direction, grant) in rows {
        let r = super::super::find(id).unwrap_or_else(|| panic!("{id} is registered"));
        k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.spec.floor, r.spec.direction, r.spec.proof, r.spec.grant), (floor, direction, Proof::Click, grant), "{id}");
        assert!(crate::permission::walls::V1_ACTIONS.contains(&id), "{id} is a v1 action");
        assert!(super::super::not_cardable().iter().all(|n| n.id != id), "{id}: a card, not a not-cardable row");
    }
    assert_eq!(super::super::find(API_KEY).expect("api key").spec.form.map(|f| f.id), Some("workspace-api-key"));
    assert!(super::super::find(API_KEY).expect("api key").spec.params.is_empty(), "the key card takes no value: an agent can't pass a key");
}

// ── agent.isolation-kernel ──────────────────────────────────────────

/// The agent's `k5 agent isolation kernel on` asks the owner; off is never a card.
#[test]
fn kernel_on_teaches_the_card_and_off_does_not() {
    let _db = k2_core::db::scoped_for_test();
    let ws = seed("knw");
    let refusal = json!({"error":{"code":"owner_only","hint":"x"}});
    let p = teach("POST", crate::agent_isolation_kernel::ROUTE, json!({"mode":"on"}), refusal.clone(), &ws).expect("an Ask");
    assert_eq!((p["action"].as_str(), p["approvers"].as_str()), (Some(KERNEL), Some("owner")), "{p}");
    assert_eq!(p["command"].as_str(), Some(ask_line(KERNEL, "").as_str()), "{p}");
    let off = teach("POST", crate::agent_isolation_kernel::ROUTE, json!({"mode":"off"}), refusal, &ws);
    assert!(off.as_ref().is_none_or(|p| p.get("action").is_none()), "off: {off:?}");
}

/// Approving runs it once as the owner; Deny changes nothing; an Admin is
/// below the floor; a server that can't run the checks makes no card.
#[test]
fn kernel_allow_turns_them_on_once_and_deny_changes_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("knd");
    let ws2 = seed("kna");

    {
        let _off = OnHelper::set(false);
        let (s, v) = ask(&ws, KERNEL, json!({}));
        assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("not_available")), "{v}");
    }
    let _h = OnHelper::set(true);

    // Deny: nothing changes.
    let v = ask_ok(&ws, KERNEL, json!({}));
    let card = card_of(&v);
    let admin = login("knadm", Role::Admin);
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow" })), "owner");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Deny", "reason": "not now" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Denied);
    assert!(!k2_core::agent_kernel_checks::owner_on(), "deny changes nothing");

    // Allow: on, as the owner, once.
    let v = ask_ok(&ws2, KERNEL, json!({}));
    let card = card_of(&v);
    let (s, a) = answer_as("owner", &ws2, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    assert!(k2_core::agent_kernel_checks::owner_on(), "allow turned them on");
    let turn = last_turn(&ws2);
    assert!(turn.contains("approved by owner: Fenced agents reaching other agents' terminals and sockets is now off for this server"), "{turn}");
    // A second answer applies nothing.
    let (s, a) = answer_as("owner", &ws2, &card, json!({ "answer": "Allow" }));
    assert!(s.starts_with('4'), "the card is spent: {a}");
    // On now: asking again is already done.
    let (s, v) = ask(&ws2, KERNEL, json!({}));
    assert_eq!((s.as_str(), &v["status"]), ("200 OK", &json!("already_done")), "{v}");
}

// ── agent.principal ─────────────────────────────────────────────────

fn principal_of(ws: &Ws) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT principal_login FROM projects WHERE id = ?1", [&ws.id], |r| r.get::<_, Option<String>>(0)).expect("the row")
}

fn id_of_login(user: &str) -> String {
    k2_core::connect_users::user_uuid(user).expect("store").expect("an id")
}

/// The refusal teaches the card for its own workspace only, naming the login.
#[test]
fn principal_teaches_the_card_for_its_own_workspace_only() {
    let _db = k2_core::db::scoped_for_test();
    let ws = seed("prw");
    let other = seed("pro");
    for code in ["wrong_credential", "owner_only"] {
        let refusal = json!({"error":{"code":code,"hint":"x"}});
        let p = teach("POST", crate::agent_principal::ROUTE, json!({"workspace": ws.id, "principal": "alice"}), refusal.clone(), &ws).expect("an Ask");
        assert_eq!(p["action"].as_str(), Some(PRINCIPAL), "{code}: {p}");
        assert_eq!(p["params"], json!({"principal": "alice"}), "{code}: {p}");
        assert_eq!(p["approvers"].as_str(), Some("owner or admin"), "{code}: {p}");
        let p = teach("POST", crate::agent_principal::ROUTE, json!({"workspace": other.id, "principal": "alice"}), refusal, &ws);
        assert!(p.as_ref().is_none_or(|p| p["action"].as_str() != Some(PRINCIPAL)), "another workspace's is not this card: {p:?}");
    }
}

/// An Admin's Allow only names that Admin (else refused, the card stays
/// open); an Owner names anyone; Deny changes nothing; a login that isn't
/// there makes no card.
#[test]
fn principal_allow_binds_the_person_to_the_approver() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("prb");
    let ws2 = seed("prc");
    let alice = login("pralice", Role::Admin);
    let bob = login("prbob", Role::Admin);
    let carol = login("prcarol", Role::Member);
    let owner = login("prowner", Role::Owner);

    let (s, v) = ask(&ws, PRINCIPAL, json!({ "principal": "nobody-here" }));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");

    // Bob (an Admin) can't name Alice: refused, nothing decided.
    let v = ask_ok(&ws, PRINCIPAL, json!({ "principal": alice }));
    let card = card_of(&v);
    let (s, a) = answer_as(&bob, &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!(PRINCIPAL_NOT_YOU)), "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Pending, "the card stays open");
    assert_eq!(principal_of(&ws), None);
    // Alice herself can.
    let (s, a) = answer_as(&alice, &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    assert_eq!(principal_of(&ws), Some(id_of_login(&alice)), "set, as Alice");
    let turn = last_turn(&ws);
    assert!(turn.contains(&format!("{alice} is recorded as the person {} acts for.", ws.handle)), "{turn}");
    // The route's own audit line names who set it.
    let lines: Vec<Value> = k2_core::auth_audit::read_all().expect("audit").into_iter().filter(|e| e["event"] == crate::agent_principal::AUDIT_EVENT).collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["ingress"], "permission-card", "{lines:?}");

    // Deny: nothing changes.
    let v = ask_ok(&ws2, PRINCIPAL, json!({ "principal": carol }));
    let (s, a) = answer_as(&owner, &ws2, &card_of(&v), json!({ "answer": "Deny" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(principal_of(&ws2), None, "deny changes nothing");

    // An Owner names someone else (a Member).
    let ws3 = seed("prd");
    let v = ask_ok(&ws3, PRINCIPAL, json!({ "principal": carol }));
    let (s, a) = answer_as(&owner, &ws3, &card_of(&v), json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["action"]["result"]["outcome"]), ("200 OK", &json!("approved")), "{a}");
    assert_eq!(principal_of(&ws3), Some(id_of_login(&carol)));
    // Set already: asking again is already done.
    let (s, v) = ask(&ws3, PRINCIPAL, json!({ "principal": carol }));
    assert_eq!((s.as_str(), &v["status"]), ("200 OK", &json!("already_done")), "{v}");
}

// ── workspace.api-key ───────────────────────────────────────────────

/// A key shaped like Anthropic's. Never on a card, a turn, an answer or a log.
const KEY: &str = "sk-ant-api03-N6biteXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX";

/// The form's post, as the owner: `POST /cli/workspace/api-key {workspace, key}`.
fn form_post(ws: &Ws, key: &str) -> Value {
    let r = crate::misc_routes::handle_set_workspace_api_key(json!({ "workspace": ws.handle, "key": key }).to_string().as_bytes());
    assert!(r.status.starts_with("200"), "{} {}", r.status, r.body);
    serde_json::from_str(&r.body).expect("json")
}

#[test]
fn api_key_teaches_the_card_and_takes_no_value() {
    let _db = k2_core::db::scoped_for_test();
    let ws = seed("akw");
    let path = format!("/tmp/pc-e2-{}", ws.handle);
    for refusal in [json!({"error":"invalid or missing token"}), json!({"error":{"code":"owner_only","hint":"x"}})] {
        let p = teach("POST", super::API_KEY_ROUTE, json!({"project": path, "key": KEY}), refusal, &ws).expect("an Ask");
        assert_eq!(p["action"].as_str(), Some(API_KEY), "{p}");
        assert_eq!(p["params"], json!({}), "{p}");
        assert_eq!(p["command"].as_str(), Some(ask_line(API_KEY, "").as_str()), "{p}");
        assert!(!p.to_string().contains(KEY), "the key is never in the Ask: {p}");
    }
    // An agent can't pass a key (or anything).
    let (s, v) = ask(&ws, API_KEY, json!({ "key": KEY }));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    assert!(!v.to_string().contains(KEY), "{v}");
}

/// Allow before the form is refused and decides nothing; the owner's form
/// sets it; the card then reads "already on". The key is never echoed: not
/// by the route, the card, the request, the agent's turn or the audit log.
#[test]
fn api_key_goes_through_the_form_and_is_never_echoed() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("akf");
    let v = ask_ok(&ws, API_KEY, json!({}));
    let card = card_of(&v);
    let vw = view(&ws, &card);
    assert_eq!(vw["form"], "workspace-api-key", "{vw}");
    assert!(vw["values"].as_array().expect("values").iter().any(|kv| kv["key"] == "key" && kv["value"] == "not set"), "{vw}");
    let admin = login("akadm", Role::Admin);
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow" })), "owner");

    // Allow first: refused, the request stays open.
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("409 Conflict", &json!(super::API_KEY_FORM_FIRST)), "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::Pending);
    assert!(!super::key_set(&ws.id));

    // The form: set; the answer says only that.
    let r = form_post(&ws, KEY);
    assert_eq!(r, json!({ "success": true, "keySet": true }), "the route answers set or not set only");
    assert!(super::key_set(&ws.id));

    // Allow now: already on, nothing applied.
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id_of(&v)).state, RequestState::AlreadyDone, "{a}");

    // Nowhere the agent or the card can read holds the key.
    let doc = serde_json::to_value(k2_core::overlay::get_thread_doc(&ws.conv, &card).expect("doc").expect("card")).expect("json");
    let req = serde_json::to_string(&row(&id_of(&v)).params).expect("params");
    let turns = crate::permission::inject::sent_to(&ws.handle).join("\n");
    let audit = serde_json::to_string(&k2_core::auth_audit::read_all().expect("audit")).expect("audit json");
    for (place, text) in [("card", doc.to_string()), ("request", req), ("turns", turns), ("audit", audit), ("answer", a.to_string())] {
        assert!(!text.contains(KEY) && !text.contains(&KEY[..20]), "the key is in the {place}: {text}");
    }
    let vw = view(&ws, &card);
    assert!(vw["values"].as_array().expect("values").iter().any(|kv| kv["key"] == "key" && kv["value"] == "set"), "{vw}");
}
