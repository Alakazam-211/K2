//! The generic card (0.47.1): an unmapped refusal asks `request.once`,
//! Allow runs the exact request once as the person, a changed body, a
//! replay and a late Allow are refused, the never-list says why, a secret
//! makes no card, an agent never approves, and a specific card still wins.
//! The run goes to a test runner on this thread (`set_test_runner`), never
//! to a daemon.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use k2_core::db::schema::WorkspaceSession;
use k2_core::overlay;
use k2_core::permission::request::RequestState;
use serde_json::{json, Value};

use super::super::actions::request_once::{self, Replay};
use super::super::routes::{self, handle_gated};
use super::super::walls::{self, Refused};
use super::super::{answer, store};
use super::*;
use crate::caller_who::Who;

struct Ws {
    id: String,
    handle: String,
    conv: String,
}

fn seed(tag: &str) -> Ws {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, format!("/tmp/pc-gen-{handle}")],
    )
    .expect("seed project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    Ws { id, handle, conv }
}

fn agent(ws: &Ws) -> Who {
    Who::Agent { project_id: ws.id.clone(), session_id: format!("sess-{}", &ws.id[..8]) }
}

/// The wire's answer to `ws`'s refused request (as `teach` builds it).
fn wire(ws: &Ws, method: &str, path: &str, q: &[(&str, &str)], body: Option<Value>, response: Value) -> Value {
    let params: HashMap<String, String> = q.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let req = Refused { status: 403, method, path, params: &params, body: body.as_ref(), response: &response, workspace_id: &ws.id };
    walls::permission_on_wire(&req).unwrap_or_else(|| panic!("{path}: a 403 to a passport always says what to do"))
}

fn owner_only() -> Value {
    json!({"ok": false, "error": {"code": "owner_only", "hint": "x"}})
}

/// Ask for the card the refusal taught, as printed.
fn ask(ws: &Ws, p: &Value) -> (String, Value) {
    let body = json!({ "action": p["action"], "params": p["params"], "why": "link the two teams" });
    let r = handle_gated(routes::REQUEST, &agent(ws), true, body.to_string().as_bytes(), &HashMap::new());
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

/// What the card an ask opened says will happen. One request is the card;
/// more of them are its items.
fn card_words(ws: &Ws, asked: &Value) -> String {
    let card = asked["card"].as_str().expect("card");
    let view = overlay::card_action(&ws.conv, card).expect("db").expect("action").view.expect("view");
    let items = view["items"].as_array().cloned().unwrap_or_else(|| vec![view.clone()]);
    items.iter().map(|i| i["consequences"].as_str().unwrap_or_else(|| panic!("no words: {view}"))).collect::<Vec<_>>().join("\n")
}

fn answer_as(author: &str, ws: &Ws, card: &str, decision: &str) -> (String, Value) {
    let b = json!({ "addr": ws.handle, "id": card, "answer": decision });
    let r = crate::overlay_routes::dispatch_post_as("/cli/thread/answer", &HashMap::new(), b.to_string().as_bytes(), author);
    (r.status.to_string(), serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("{e}: {}", r.body)))
}

fn row(id: &str) -> k2_core::permission::request::PermissionRequest {
    store::get_by_display_id(id).expect("db").unwrap_or_else(|| panic!("no request {id}"))
}

/// A runner that records each run and answers `status` / `body`.
fn recording_runner(status: u16, body: Value) -> Rc<RefCell<Vec<Replay>>> {
    let runs: Rc<RefCell<Vec<Replay>>> = Rc::new(RefCell::new(Vec::new()));
    let seen = runs.clone();
    request_once::set_test_runner(Some(Box::new(move |r: &Replay| {
        seen.borrow_mut().push(r.clone());
        Ok((status, body.to_string()))
    })));
    runs
}

struct NoRunner;
impl Drop for NoRunner {
    fn drop(&mut self) {
        request_once::set_test_runner(None);
    }
}

// ── the card and its one run ────────────────────────────────────────

/// An unmapped refusal (no wall row, no machine hint, no never row)
/// teaches request.once with the kept request's ref and hash; the card
/// names the exact request; Allow runs it once as the person who clicked,
/// and the agent's answer has its secrets taken out.
#[test]
fn generic_card_unmapped_refusal_asks_and_allow_runs_it_once() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _reset = NoRunner;
    let ws = seed("gca");
    let body = json!({"team": "design", "with": "onboarding"});
    let p = wire(&ws, "POST", "/cli/agent-templates/add", &[("dryRun", "0")], Some(body.clone()), owner_only());
    assert_eq!(p["action"], request_once::ACTION, "{p}");
    assert_eq!(p["approvers"], "owner or admin", "an Admin-floor route asks an Owner or Admin: {p}");
    let r = p["params"]["ref"].as_str().unwrap_or_else(|| panic!("no ref: {p}")).to_string();
    let hash = p["params"]["hash"].as_str().unwrap_or_else(|| panic!("no hash: {p}")).to_string();
    assert!(r.starts_with("rq_") && hash.len() == 64, "{p}");
    assert!(p["tail"].as_str().is_some_and(|t| t.starts_with("permission request request.once ") && t.contains(&r) && t.contains(&hash)), "{p}");
    // The same refusal again keeps the same ref (one card, not two).
    let again = wire(&ws, "POST", "/cli/agent-templates/add", &[("dryRun", "0")], Some(body.clone()), owner_only());
    assert_eq!(again["params"], p["params"], "{again}");
    // The token is never part of the exact request.
    let with_token = wire(&ws, "POST", "/cli/agent-templates/add", &[("dryRun", "0"), ("token", "sess.secret")], Some(body.clone()), owner_only());
    assert_eq!(with_token["params"], p["params"], "the passport is not the request: {with_token}");

    let (s, v) = ask(&ws, &p);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["status"], "pending", "{v}");
    assert_eq!(v["approvers"], "owner or admin", "{v}");
    let expires = v["expiresAt"].as_i64().expect("expiresAt") - overlay::now_secs();
    assert!((request_once::TTL_SECS - 5..=request_once::TTL_SECS).contains(&expires), "a 15-minute card: {expires}");
    let text = v["text"].as_str().expect("text");
    assert!(text.contains("POST /cli/agent-templates/add") && text.contains("read or change agent templates"), "the card names the exact request: {text}");
    let consequences = v["consequences"].as_str().expect("consequences");
    assert!(consequences.contains("\"team\":\"design\"") && consequences.contains("dryRun=0") && consequences.contains(&hash[..12]), "{consequences}");
    let id = v["id"].as_str().expect("id").to_string();
    let card = v["card"].as_str().expect("card").to_string();

    let runs = recording_runner(200, json!({"ok": true, "linked": "design", "token": "k2skn_abcdefghijklmnopqrstu"}));
    let (s, a) = answer_as("owner", &ws, &card, "Allow");
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(runs.borrow().len(), 1, "it ran exactly once");
    let run = runs.borrow()[0].clone();
    assert_eq!((run.method.as_str(), run.path.as_str()), ("POST", "/cli/agent-templates/add"));
    assert_eq!(run.body, Some(body.clone()), "the exact body");
    assert_eq!(run.query.get("dryRun").map(String::as_str), Some("0"), "the exact query");
    assert!(!run.query.contains_key("token"), "never the agent's passport");
    assert_eq!(run.who, crate::permission::actions::Answerer::OwnerToken, "as the person who clicked");
    let done = row(&id);
    assert_eq!(done.state, RequestState::Approved, "{done:?}");
    let msg = done.result_message.clone().unwrap_or_default();
    assert!(msg.contains("HTTP 200") && msg.contains("\"linked\":\"design\""), "{msg}");
    assert!(!msg.contains("k2skn_"), "the answer's secrets are taken out: {msg}");

    // The Access Audit line names the clicker, the asking agent and its
    // workspace, the card's ref and the request's hash (Steward 12-08).
    let lines = k2_core::auth_audit::read_all().expect("read the audit log");
    let runs_logged: Vec<&Value> = lines
        .iter()
        .filter(|l| l["event"] == request_once::AUDIT_EVENT && l["detail"]["cardRef"] == r.as_str())
        .collect();
    assert_eq!(runs_logged.len(), 1, "one audit line per run: {lines:?}");
    let d = &runs_logged[0]["detail"];
    assert_eq!(d["clicker"], "owner", "{d}");
    assert_eq!(d["askingAgent"], ws.handle.as_str(), "{d}");
    assert_eq!(d["askingWorkspace"], ws.id.as_str(), "{d}");
    assert_eq!(d["askingSession"], format!("sess-{}", &ws.id[..8]), "{d}");
    assert_eq!(d["requestHash"], hash.as_str(), "{d}");
    assert_eq!(d["request"], id.as_str(), "{d}");
    assert_eq!((d["method"].as_str(), d["path"].as_str(), d["status"].as_u64()), (Some("POST"), Some("/cli/agent-templates/add"), Some(200)), "{d}");
    assert!(!runs_logged[0].to_string().contains("k2skn_") && !runs_logged[0].to_string().contains("design"), "never the body or the answer: {d}");

    // Answering again decides nothing and runs nothing.
    let (s, _) = answer_as("owner", &ws, &card, "Allow");
    assert_ne!(s, "200 OK");
    assert_eq!(runs.borrow().len(), 1, "never a second run");
}

/// The approver is the route's own floor: an Owner route asks the owner,
/// and an Admin login can't answer it (its role read at the click).
#[test]
fn generic_card_owner_route_asks_the_owner_and_an_admin_cant_answer() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _reset = NoRunner;
    let ws = seed("gco");
    assert_eq!(approver_floor("/cli/api-keys/disable", "POST"), Floor::Owner);
    assert_eq!(approver_floor("/cli/agent-templates/add", "POST"), Floor::Admin);
    assert_eq!(approver_floor("/cli/agent-templates/show", "GET"), Floor::Admin, "a Member route still asks an Owner or Admin: Admin tier");
    assert_eq!(approver_floor("/cli/no/such/route", "POST"), Floor::Owner, "unclassified: the owner");
    let p = wire(&ws, "POST", "/cli/api-keys/disable", &[], Some(json!({"id": "key_1"})), owner_only());
    assert_eq!((p["action"].as_str(), p["approvers"].as_str()), (Some(request_once::ACTION), Some("owner")), "{p}");
    let (s, v) = ask(&ws, &p);
    assert_eq!(s, "200 OK", "{v}");
    assert_eq!(v["approvers"], "owner", "{v}");
    let card = v["card"].as_str().expect("card").to_string();
    let user = format!("adm{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
    k2_core::connect_users::add_user(&user, "password123").expect("add_user");
    k2_core::connect_users::set_role(&user, k2_core::connect_users::Role::Admin).expect("set_role");
    let runs = recording_runner(200, json!({"ok": true}));
    let (s, a) = answer_as(&user, &ws, &card, "Allow");
    assert_eq!(s, "403 Forbidden", "{a}");
    assert_eq!(a["error"]["code"], "action_card_person_only", "{a}");
    assert!(runs.borrow().is_empty(), "nothing ran");
    assert_eq!(row(v["id"].as_str().expect("id")).state, RequestState::Pending, "still open for the owner");
}

/// A changed body, a replay and a late Allow are refused; none runs.
#[test]
fn generic_card_changed_body_replay_and_late_allow_are_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _reset = NoRunner;
    let ws = seed("gcb");
    // A long body: the request's hash catches a change anywhere in it.
    // Words, not one long token: a 40+ character token reads as a secret.
    let long = "pad ".repeat(150);
    let body = json!({"team": "design", "note": format!("{long}-first")});
    let p = wire(&ws, "POST", "/cli/agent-templates/add", &[], Some(body), owner_only());
    let r = p["params"]["ref"].as_str().expect("ref").to_string();
    let (_, v) = ask(&ws, &p);
    let card = v["card"].as_str().expect("card").to_string();
    let id = v["id"].as_str().expect("id").to_string();
    request_once::tamper_body(&r, json!({"team": "design", "note": format!("{long}-other")}));
    let runs = recording_runner(200, json!({"ok": true}));
    let (_, a) = answer_as("owner", &ws, &card, "Allow");
    assert!(runs.borrow().is_empty(), "a changed body never runs: {a}");
    let done = row(&id);
    assert_eq!(done.state, RequestState::Stale, "{done:?}");
    assert!(done.result_message.unwrap_or_default().contains("changed after it was asked"), "{a}");

    // A replay: the first one runs, a second ask with the same ref is refused.
    let p = wire(&ws, "POST", "/cli/agent-templates/remove", &[], Some(json!({"team": "design"})), owner_only());
    let (_, v) = ask(&ws, &p);
    let (s, a) = answer_as("owner", &ws, v["card"].as_str().expect("card"), "Allow");
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(runs.borrow().len(), 1, "{a}");
    let (s, again) = ask(&ws, &p);
    assert_eq!((s.as_str(), again["error"]["code"].as_str()), ("400 Bad Request", Some("bad_params")), "{again}");
    assert!(again["error"]["hint"].as_str().unwrap_or("").contains("already ran once"), "{again}");
    // The kept request can't run twice, whoever asks for it.
    let ctx = crate::permission::actions::Ctx {
        workspace_id: ws.id.clone(),
        workspace_handle: ws.handle.clone(),
        params: p["params"].as_object().cloned().expect("params"),
    };
    let reg = crate::permission::actions::find(request_once::ACTION).expect("registered");
    assert!(matches!(reg.apply_named(&ctx, &crate::permission::actions::Answerer::OwnerToken, None), crate::permission::actions::Applied::Refused { .. }));
    assert_eq!(runs.borrow().len(), 1, "never twice");
    // The same request refused again is a new card.
    let fresh = wire(&ws, "POST", "/cli/agent-templates/remove", &[], Some(json!({"team": "design"})), owner_only());
    assert_ne!(fresh["params"]["ref"], p["params"]["ref"], "{fresh}");

    // A late Allow: past its 15 minutes, refused.
    let p = wire(&ws, "POST", "/cli/agent-templates/add", &[], Some(json!({"team": "late"})), owner_only());
    let (_, v) = ask(&ws, &p);
    request_once::set_expires_at(p["params"]["ref"].as_str().expect("ref"), overlay::now_secs() - 1);
    let (_, a) = answer_as("owner", &ws, v["card"].as_str().expect("card"), "Allow");
    assert_eq!(runs.borrow().len(), 1, "a late Allow never runs: {a}");
    let late = row(v["id"].as_str().expect("id"));
    assert_eq!(late.state, RequestState::Stale, "{late:?}");
    // And a hash that isn't the kept request's is refused at the ask.
    let mut forged = p.clone();
    forged["params"]["hash"] = json!("0".repeat(64));
    let (s, f) = ask(&ws, &forged);
    assert_eq!(s, "400 Bad Request", "{f}");
}

// ── the never-list ──────────────────────────────────────────────────

/// Each audit "Can't be a card" family keeps a refusal whose one line says
/// why, never Settings and never "It can't be requested". Dropping any of
/// these rows turns this red.
#[test]
fn generic_card_never_list_rows_give_their_reason_and_no_settings() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gcn");
    let other = seed("gco");
    let cases: Vec<(&str, &str, Option<Value>, Value, &str)> = vec![
        ("POST", "/cli/vault/reveal", Some(json!({"name": "PIN"})), owner_only(), "C-281"),
        ("POST", "/cli/vault/recovery/show-once", None, owner_only(), "C-282"),
        ("POST", "/cli/vault/backup/recipient", Some(json!({"recipient": "age1xyz"})), owner_only(), "C-83"),
        ("POST", "/cli/app/remote-pass/rotate", Some(json!({"app": "jobs"})), owner_only(), "C-208"),
        ("POST", "/cli/app/key/mint", Some(json!({"app": "jobs", "deliver": "show"})), owner_only(), "C-209"),
        ("POST", "/cli/mail/profile", Some(json!({"address": "a@b.c"})), owner_only(), "C-242"),
        ("POST", "/cli/sew/server/recovery-key", None, owner_only(), "C-268"),
        ("POST", "/cli/sew/pass", None, owner_only(), "C-262"),
        ("POST", "/cli/remote-session/grant", None, owner_only(), "C-103"),
        ("POST", "/cli/root-helper/update", None, owner_only(), "C-350"),
        ("POST", "/cli/app/box/prepare", Some(json!({"installPodman": true})), owner_only(), "C-350"),
        ("POST", "/cli/ci/signer/add", None, owner_only(), "C-175"),
        ("POST", "/cli/compute/run", None, json!({"error": {"code": "package_denied"}}), "C-72"),
        ("POST", "/cli/app/box-service", None, json!({"error": {"code": "box_service_refused"}}), "C-218"),
        ("POST", "/cli/zen/garden/lock", Some(json!({"garden": "garden-2", "locked": false})), owner_only(), "C-89"),
        ("POST", "/cli/approve/answer", None, owner_only(), "C-152"),
        ("POST", "/cli/daemon/hook-revoke-all", None, owner_only(), "C-108"),
        ("POST", "/cli/thread/answer", None, json!({"error": {"code": "action_card_person_only"}}), "C-154"),
        ("POST", "/cli/agent-access/set", Some(json!({"toggle": "permission_cards", "value": true})), owner_only(), "C-89"),
        ("POST", "/cli/agent-templates/add", Some(json!({"workspace": other.handle})), owner_only(), "C-35"),
        // The Steward's no-card list (owner-card sweep, 12-03).
        ("POST", "/cli/users/set-role", Some(json!({"username": "dana", "role": "admin"})), owner_only(), "S-1"),
        ("POST", "/cli/agent-isolation/layout", Some(json!({"op": "off"})), owner_only(), "S-2"),
        ("POST", "/cli/settings/update", Some(json!({"cardTiers": false})), owner_only(), "S-3"),
        ("POST", "/cli/api-keys/create", Some(json!({"label": "ci"})), owner_only(), "S-4"),
        ("POST", "/cli/vault/rekey", None, owner_only(), "S-5"),
        ("POST", "/cli/app/compat/set", Some(json!({"app": "jobs", "key": "anon", "value": "on"})), owner_only(), "S-P"),
        ("POST", "/cli/vault/grant", Some(json!({"name": "PIN", "to": "ws:sales"})), json!({"error": {"code": "vault_owner_confirm_required"}}), "S-P"),
    ];
    for (method, path, body, response, audit) in cases {
        let p = wire(&ws, method, path, &[], body.clone(), response);
        assert_eq!(p["requestable"], false, "{path}: {p}");
        assert_eq!(p["never"], true, "{path}: {p}");
        assert!(p.get("action").is_none() && p.get("command").is_none(), "{path}: no card: {p}");
        let hint = p["hint"].as_str().unwrap_or_else(|| panic!("{path}: a reason line: {p}"));
        let row = NEVER.iter().find(|n| n.reason == hint).unwrap_or_else(|| panic!("{path}: not a never row's reason: {hint}"));
        assert_eq!(row.audit, audit, "{path}: {hint}");
        assert!(!hint.contains("Settings") && !hint.contains("can't be requested") && !hint.contains('\n'), "{path}: {hint}");
    }
    // Locking a Garden is a card (Steward 12-07); only lifting it is never.
    let p = wire(&ws, "POST", "/cli/zen/garden/lock", &[], Some(json!({"garden": "garden-2", "locked": true})), owner_only());
    assert_eq!(p["action"], request_once::ACTION, "{p}");
    // Showing a minted key is never; the default vault delivery is a card.
    let p = wire(&ws, "POST", "/cli/app/key/mint", &[], Some(json!({"app": "jobs"})), owner_only());
    assert_eq!(p["action"], request_once::ACTION, "{p}");
    // The asker's own workspace named: a card, not "another workspace".
    let p = wire(&ws, "POST", "/cli/agent-templates/add", &[], Some(json!({"workspace": ws.handle})), owner_only());
    assert_eq!(p["action"], request_once::ACTION, "{p}");
    // Every reason: one plain line, no Settings.
    for n in NEVER {
        assert!(!n.reason.is_empty() && n.reason.chars().count() <= 200 && n.reason.ends_with('.'), "{}: {}", n.audit, n.reason);
        assert!(!n.reason.contains("Settings") && !n.reason.contains("can't be requested"), "{}: {}", n.audit, n.reason);
        assert!(["C-", "S-", "TC-", "ISO-", "OW-"].iter().any(|p| n.audit.starts_with(p)), "{}", n.audit);
    }
}

/// A body (or query) that carries a secret never goes on a card.
#[test]
fn generic_card_secret_body_makes_no_card() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gcs");
    for (q, body) in [
        (vec![], Some(json!({"team": "design", "password": "hunter2hunter2"}))),
        (vec![], Some(json!({"team": "design", "note": "use ghp_abcdefghijklmnopqrstuvwxyz0123"}))),
        (vec![], Some(json!({"nested": {"apiKey": "abcdef123456"}}))),
        (vec![("secret", "s3cr3t-value")], None),
    ] {
        let p = wire(&ws, "POST", "/cli/agent-templates/add", &q, body.clone(), owner_only());
        assert_eq!(p["requestable"], false, "{body:?}: {p}");
        assert_eq!(p["hint"], SECRET_REASON, "{body:?}: {p}");
        assert!(p.get("action").is_none(), "{p}");
    }
    assert!(!carries_secret(&HashMap::new(), Some(&json!({"version": "0".repeat(64), "team": "design"}))), "a content hash is no secret");

    // The answer the agent sees: secret-named values and token shapes out.
    let shown = request_once::shown_answer(&json!({"ok": true, "password": "pw", "items": [{"apiKey": "k"}], "note": "ghp_abcdefghijklmnopqrstuvwxyz0123 done"}).to_string());
    assert!(!shown.contains("ghp_") && !shown.contains("\"pw\"") && !shown.contains("\"k\""), "{shown}");
    assert!(shown.contains("\"ok\":true") && shown.contains("done"), "{shown}");
}

/// An agent never approves a card: one its own workspace raised is refused
/// `self_approval`, before anything is decided or run.
#[test]
fn generic_card_self_approval_is_refused() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _reset = NoRunner;
    let ws = seed("gcx");
    let p = wire(&ws, "POST", "/cli/agent-templates/add", &[], Some(json!({"team": "self"})), owner_only());
    let (_, v) = ask(&ws, &p);
    let card = v["card"].as_str().expect("card").to_string();
    let action = overlay::card_action(&ws.conv, &card).expect("db").expect("the card's action");
    let runs = recording_runner(200, json!({"ok": true}));
    let params: HashMap<String, String> = [("answer", "Allow"), ("principal_bound", "1"), ("project_id", ws.id.as_str())]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let r = answer::answer(
        &params,
        answer::CardRef { conversation_id: &ws.conv, card_id: &card },
        &action,
        &crate::permission::actions::Answerer::OwnerToken,
        None,
    );
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    let b: Value = serde_json::from_str(&r.body).expect("json");
    assert_eq!(b["error"]["code"], "self_approval", "{b}");
    assert!(runs.borrow().is_empty(), "nothing ran");
    assert_eq!(row(v["id"].as_str().expect("id")).state, RequestState::Pending, "nothing decided");
    // Another agent's passport: never an answer either.
    let mut other = params.clone();
    other.insert("project_id".into(), uuid::Uuid::new_v4().to_string());
    let r = answer::answer(&other, answer::CardRef { conversation_id: &ws.conv, card_id: &card }, &action, &crate::permission::actions::Answerer::OwnerToken, None);
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    assert!(runs.borrow().is_empty(), "nothing ran");
}

/// A refusal a specific card maps still teaches that card, not the generic
/// one; a machine-only code keeps its hint.
#[test]
fn generic_card_specific_card_still_wins() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gcw");
    let p = wire(&ws, "POST", "/cli/llm/accounts/refresh", &[], Some(json!({"id": "acc_0123"})), owner_only());
    assert_eq!(p["action"], "llm.tokens-refresh", "{p}");
    let p = wire(&ws, "GET", "/cli/compute/nodes", &[], None, json!({"error": {"code": "compute_off", "hint": "x"}}));
    assert_eq!(p["action"], "compute.use", "{p}");
    let p = wire(&ws, "POST", "/cli/compute/nodes/admin", &[("node", "rig4")], None, json!({"error": {"code": "remote_admin_off"}}));
    assert_eq!(p["where"], k2_core::permission::request::WHERE_AT_MACHINE, "{p}");
    assert!(p["hint"].as_str().is_some_and(|h| h.contains("rig4")), "{p}");
    // A row's own "not a card" still answers as it did (no generic card).
    let p = wire(&ws, "POST", "/cli/mail/config/forward-new-per-day", &[], None, owner_only());
    assert_eq!(p["requestable"], false, "{p}");
    assert!(p.get("never").is_none(), "a row's own answer, not the never-list: {p}");
}

/// With the card tiers on and an agent's Admin cards off, a refusal that
/// would have been a generic card raises none: it says Admin cards are off
/// and asks its person to turn them on (never Settings). A never row and a
/// specific wall keep today's admin-off answer: nothing.
#[test]
fn generic_card_admin_off_asks_to_turn_admin_cards_on() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _cards = k2_core::test_env::EnvVar::set(k2_core::permission::ENV_FORCE_ON, "1");
    let _tiers = k2_core::test_env::EnvVar::set(k2_core::permission::ENV_TIERS_FORCE_ON, "1");
    let ws = seed("gcf");
    k2_core::workspace::settings::set_agents_can_request_permissions(&ws.id, false).expect("admin cards off");
    let teach = |path: &str, body: Value| -> Option<Value> {
        let out = walls::teach("403 Forbidden", "POST", path, &HashMap::new(), Some(&body), &ws.id, &owner_only().to_string())?;
        let v: Value = serde_json::from_str(&out).expect("json");
        Some(v["permission"].clone())
    };
    let p = teach("/cli/agent-templates/add", json!({"team": "design"})).expect("an answer");
    assert_eq!(p["adminCardsOff"], true, "{p}");
    assert!(p.get("action").is_none(), "no card was raised: {p}");
    let hint = p["hint"].as_str().expect("hint");
    assert!(hint.contains("Admin permission cards are off") && !hint.contains("Settings"), "{hint}");
    let tail = p["tail"].as_str().expect("tail");
    assert!(tail.starts_with("tickets ask ") && tail.contains("admin on") && tail.contains("POST /cli/agent-templates/add"), "{tail}");
    assert!(p["command"].as_str().is_some_and(|c| c.ends_with(tail)), "{p}");
    assert!(teach("/cli/vault/reveal", json!({"name": "PIN"})).is_none(), "a never row: today's admin-off answer");
    assert!(teach("/cli/llm/accounts/refresh", json!({"id": "acc_1"})).is_none(), "a specific wall: today's admin-off answer");
    // Admin cards on: the generic card itself.
    k2_core::workspace::settings::set_agents_can_request_permissions(&ws.id, true).expect("admin cards on");
    let p = teach("/cli/agent-templates/add", json!({"team": "design"})).expect("an answer");
    assert_eq!(p["action"], request_once::ACTION, "{p}");
}

// ── every route has one answer ──────────────────────────────────────

/// Every classified route, per method, is agent-allowed, a specific card's
/// (a wall row on its path), on the never-list, or the generic card's
/// (whose approver its own floor gives). Every never route row and every
/// description names a real route, so none is dead.
#[test]
fn generic_card_every_route_is_allowed_specific_generic_or_never() {
    let (mut allowed, mut specific, mut never, mut generic) = (0, 0, 0, 0);
    let routes = crate::routes::route_policy::ROUTES;
    let route_never = |path: &str, method: &str| {
        NEVER.iter().any(|n| match n.matches {
            NeverMatch::Route { prefix, method: m } => path.starts_with(prefix) && method_ok(m, method),
            _ => false,
        })
    };
    for r in routes {
        for (method, floor) in [("GET", r.get), ("POST", r.post)] {
            if floor.is_none() {
                continue;
            }
            if route_never(r.path, method) {
                never += 1;
            } else if walls::ROWS.iter().any(|w| w.prefix != "/cli/" && r.path.starts_with(w.prefix)) {
                specific += 1;
            } else if crate::session_token::is_agent_verb(r.path) {
                allowed += 1;
            } else {
                let f = approver_floor(r.path, method);
                assert!(matches!(f, Floor::Owner | Floor::Admin), "{method} {}: {f:?}", r.path);
                generic += 1;
            }
        }
    }
    assert!(never > 50 && specific > 100 && allowed > 0 && generic > 100, "allowed {allowed}, specific {specific}, never {never}, generic {generic}");
    // The handover to K5 (C-251) has routes in brand k2 builds only
    // (routes/policy/k5_handover.rs); its never row stays in brands k2 and
    // k5, and a partner build (no route, none of the switch's words) has none.
    let bridge_only = |p: &str| !cfg!(k2_bridge_serve) && p.starts_with("/cli/k5-handover/");
    for n in NEVER {
        let prefix = match n.matches {
            NeverMatch::Route { prefix, .. } | NeverMatch::RouteWith { prefix, .. } | NeverMatch::RouteAnyKey { prefix, .. } => prefix,
            NeverMatch::Exact { path, .. } => {
                assert!(routes.iter().any(|r| r.path == path) || bridge_only(path), "{}: never row {path} names no route", n.audit);
                continue;
            }
            _ => continue,
        };
        assert!(routes.iter().any(|r| r.path.starts_with(prefix)) || bridge_only(prefix), "{}: never row {prefix} names no route", n.audit);
    }
    for (prefix, words) in DESCRIPTIONS {
        assert!(routes.iter().any(|r| r.path.starts_with(prefix)), "description {prefix} names no route");
        assert!(!words.is_empty() && !words.contains("Settings"), "{prefix}");
    }
    assert_eq!(describe("/cli/agent-templates/add"), "read or change agent templates");
    assert_eq!(describe("/cli/zzz/none"), format!("{} action /cli/zzz/none", k2_core::product_name!()));
}

/// "Get beta updates" from an agent (`k5 settings set betaUpdates true`,
/// refused over TCP): the generic card, asked of an Owner or Admin (the
/// key's own floor), never "can't be requested".
#[test]
fn generic_card_beta_updates_asks_an_owner_or_admin() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gcb");
    for body in [json!({"betaUpdates": true}), json!({"betaUpdates": false})] {
        let refusal = serde_json::from_str::<Value>(walls::SETTINGS_TCP_REFUSAL_BODY).expect("json");
        let p = wire(&ws, "POST", "/cli/settings/update", &[], Some(body.clone()), refusal);
        assert_eq!(p["action"], request_once::ACTION, "{body}: {p}");
        assert_eq!(p["approvers"], "owner or admin", "{body}: {p}");
        assert!(p.get("never").is_none(), "{body}: {p}");
    }
}

/// The card shows the whole request, query and body, or there is no card.
#[test]
fn generic_card_shows_the_whole_request_or_there_is_none() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gcf");
    let words = "word ".repeat(300);
    let body = json!({"team": "design", "note": format!("{words}the end")});
    let p = wire(&ws, "POST", "/cli/agent-templates/add", &[("a", words.as_str()), ("z", "last")], Some(body), owner_only());
    let (_, v) = ask(&ws, &p);
    let said = card_words(&ws, &v);
    assert!(said.contains("z=last") && said.contains("the end") && !said.contains('…'), "{said}");
    // A character nobody would see, or that turns text around, is spelled out.
    let p = wire(&ws, "POST", "/cli/agent-templates/add", &[], Some(json!({"team": "a\u{202e}b\u{200b}c"})), owner_only());
    let said = card_words(&ws, &ask(&ws, &p).1);
    assert!(said.contains("a\\u{202e}b\\u{200b}c"), "{said}");
    // Too long to show: refused, with the reason, whichever part is long.
    let long = "word ".repeat(1000);
    for (q, b) in [(vec![], Some(json!({"team": long.clone()}))), (vec![("a", long.as_str())], Some(json!({"team": "x"}))), (vec![("a", long.as_str())], None)] {
        let p = wire(&ws, "POST", "/cli/agent-templates/add", &q, b, owner_only());
        assert_eq!(p["requestable"], false, "{p}");
        assert!(p["hint"].as_str().is_some_and(|h| h.contains("shows the whole request") && h.contains("too long to show")), "{p}");
    }
}

/// One exact request is read on its own card, never under "Allow all".
#[test]
fn generic_card_is_never_part_of_allow_all() {
    let r = super::super::present::find_action(request_once::ACTION).expect("registered");
    assert!(!super::super::present::batchable(&r));
}

/// No one-off card runs a route that acts with a person's badge; each says
/// why, in one plain line.
#[test]
fn generic_card_never_carries_a_persons_badge() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gcp");
    for n in super::super::badge_routes::BADGE_ROUTES {
        let NeverMatch::Exact { path, .. } = n.matches else { panic!("{}", n.reason) };
        let params = HashMap::new();
        let response = owner_only();
        let req = Refused { status: 403, method: "POST", path, params: &params, body: None, response: &response, workspace_id: &ws.id };
        let v = fallthrough(&req);
        assert_eq!((&v["requestable"], &v["never"], &v["hint"]), (&json!(false), &json!(true), &json!(n.reason)), "{path}");
        assert!(n.reason.chars().count() <= 200 && n.reason.ends_with('.') && !n.reason.contains("Settings"), "{path}");
    }
    // Reading the same families isn't that.
    let p = fallthrough(&Refused { status: 403, method: "GET", path: "/cli/sessions/past", params: &HashMap::new(), body: None, response: &owner_only(), workspace_id: &ws.id });
    assert_eq!(p["action"], request_once::ACTION, "{p}");
}

/// A request that names another workspace, under any key, gets no card.
#[test]
fn generic_card_reads_every_workspace_key() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let (ws, other) = (seed("gco"), seed("gcq"));
    let ask_with = |q: &[(&str, &str)], b: Option<Value>| wire(&ws, "POST", "/cli/agent-templates/add", q, b, owner_only());
    for key in crate::own_workspace_routes::WORKSPACE_KEYS {
        for named in [other.id.as_str(), other.handle.as_str()] {
            assert_eq!(ask_with(&[(*key, named)], None)["never"], true, "{key}={named}");
            assert_eq!(ask_with(&[], Some(json!({ *key: named })))["never"], true, "{key}: {named}");
        }
        assert_eq!(ask_with(&[(*key, &ws.id)], None)["action"], request_once::ACTION, "{key}: its own");
    }
    assert_eq!(ask_with(&[], Some(json!({ "id": other.id })))["never"], true, "another workspace's id");
    assert_eq!(ask_with(&[], Some(json!({ "id": other.handle })))["action"], request_once::ACTION, "an id that only looks like a handle");
    assert_eq!(ask_with(&[("client_claim.project", &other.handle), ("project", &ws.id)], None)["never"], true, "what it named before its own was set");
}

/// An agent may ask for a preset, shown whole; one that names a vault
/// secret its workspace has no grant for gets no card, and one it may name
/// asks an Owner.
#[test]
fn generic_card_preset_names_only_secrets_the_workspace_may_use() {
    use k2_vault::{Actor, Delivery, Kind, Namespace, PutRequest, Scope, SecretBytes, SecretStore};
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("gcv");
    let v = crate::vault::ensure_test_vault();
    let put = |scope: Scope| {
        let name = format!("GCV_{}", uuid::Uuid::new_v4().simple().to_string()[..10].to_ascii_uppercase());
        let mut r = PutRequest::new(Namespace::User, scope, &name, Kind::ApiKey);
        r.hosts = vec!["api.example.com".into()];
        r.default_delivery = Some(Delivery::Env);
        r.delivery_ceiling = Some(Delivery::Env);
        v.put(r, SecretBytes::from_slice(b"k2test_gcv"), &Actor::Owner).expect("put");
        name
    };
    let save = |env: Option<String>| wire(&ws, "POST", "/cli/presets/create", &[], Some(json!({"label": "mine", "command": "codex", "env": env})), owner_only());
    let plain = save(None);
    assert_eq!((&plain["action"], &plain["approvers"]), (&json!(request_once::ACTION), &json!("owner or admin")), "{plain}");
    let theirs = put(Scope::server());
    let p = save(Some(json!({ "KEY": format!("k2v://server/{theirs}") }).to_string()));
    assert_eq!(p["never"], true, "{p}");
    assert!(p["hint"].as_str().is_some_and(|h| h.contains(&theirs) && h.contains("no grant")), "{p}");
    // However the environment's text spells it.
    let hex = format!("\\u{:04x}{}", theirs.as_bytes()[0], &theirs[1..]);
    for spelled in [format!(r#"{{"KEY":"\u006b2v://server/{theirs}"}}"#), format!(r#"{{"KEY":"k2v:\/\/server\/{theirs}"}}"#), format!(r#"{{"KEY":"k2v://server/{hex}"}}"#)] {
        let p = save(Some(spelled.clone()));
        assert!(p["never"] == true && p["hint"].as_str().is_some_and(|h| h.contains(&theirs)), "{spelled}: {p}");
    }
    let own = put(Scope::workspace(ws.id.clone()));
    let p = save(Some(json!({ "KEY": format!("k2v://ws/{}/{own}", ws.handle) }).to_string()));
    assert_eq!((&p["action"], &p["approvers"]), (&json!(request_once::ACTION), &json!("owner")), "{p}");
    // A saved preset that names one: its command is an Owner's to change,
    // its name an Admin's.
    let env = json!({ "KEY": format!("k2v://server/{theirs}") }).to_string();
    let saved = k2_core::db_ops::presets_create_full(None, "kept", "codex", None, None, Some(&env), None).expect("saved");
    let update = |b: Value| wire(&ws, "POST", "/cli/presets/update", &[], Some(b), owner_only());
    // The card says why an Owner is asked.
    let why = "Only an Owner can allow this: the preset hands out a vault secret that not every workspace has a grant for.";
    let renamed = update(json!({ "id": saved.id, "label": "renamed" }));
    assert_eq!(renamed["approvers"], "owner or admin");
    assert!(!card_words(&ws, &ask(&ws, &renamed).1).contains("Only an Owner"));
    let p = update(json!({ "id": saved.id, "command": "codex --yolo" }));
    assert_eq!(p["approvers"], "owner");
    let said = card_words(&ws, &ask(&ws, &p).1);
    assert!(said.contains(why) && said.contains("codex --yolo"), "{said}");
    // With a grant for every workspace, as an Admin's own save: an Admin's.
    let grant = k2_vault::GrantRequest {
        selector: crate::vault::selector_for_ref(&format!("k2v://server/{theirs}")).expect("selector"),
        consumer: k2_vault::Consumer::all_workspaces(),
        delivery: Delivery::Env,
        env_name: None,
        file_name: None,
        hosts_narrowed: None,
        expires_at: None,
        version: None,
    };
    v.grant(grant, &Actor::Owner).expect("grant");
    assert_eq!(update(json!({ "id": saved.id, "command": "codex --other" }))["approvers"], "owner or admin");
    assert_eq!(save(Some(env))["approvers"], "owner or admin");
}
