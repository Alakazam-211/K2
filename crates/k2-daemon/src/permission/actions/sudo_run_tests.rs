//! `sudo.run` end to end: the agent asks with the refusal's line, the owner
//! allows with a fresh confirm, and the fake root helper gets exactly that
//! argv once (approval `card`, ref = the request). Deny, expiry, a fence
//! at the click, changed values, an Admin and a missing confirm run
//! nothing.

use k2_core::connect_users::Role;
use k2_core::permission::catalog::{Direction, Floor, Grant, Proof};
use k2_core::permission::request::RequestState;
use k2_root_proto::rootexec::{self, Approval};
use serde_json::{json, Value};

use super::super::held::tests::{answer_as, ask, ask_ok, below_floor, card_of, id_of, login, row, seed, view, Ws};
use super::*;
use crate::agent_sudo::tests::{env, set_fence, use_host, FakeHost};

struct Env {
    _e: crate::agent_sudo::tests::Env,
    vault: std::sync::Arc<k2_vault::LocalVault>,
}

fn setup() -> Env {
    let e = env();
    let vault = crate::vault::ensure_test_vault();
    Env { _e: e, vault }
}

fn argv() -> Vec<String> {
    ["tee", "/etc/motd", "hello world"].iter().map(|s| s.to_string()).collect()
}

fn asked(ws: &Ws) -> (String, String) {
    let v = ask_ok(ws, ACTION, json!({ "argv": rootexec::argv_line(&argv()), "cwd": "/srv" }));
    (id_of(&v), card_of(&v))
}

fn allow(e: &Env, ws: &Ws, id: &str, card: &str) -> (String, Value) {
    let tok = e.vault.confirm.mint(CONFIRM, Some(id), "owner", "local-auth");
    answer_as("owner", ws, card, json!({ "answer": "Allow", "confirmToken": tok }))
}

#[test]
fn the_card_is_the_owners_once_with_a_fresh_confirm() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find(ACTION).expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((r.spec.floor, r.spec.grant, r.spec.direction), (Floor::Owner, Grant::OneTime, Direction::Loosen));
    assert_eq!(r.spec.proof, Proof::SettingsConfirm { action: k2_core::permission::catalog::ConfirmAction::SudoRun });
    assert_eq!(k2_core::permission::catalog::ConfirmAction::SudoRun.as_str(), CONFIRM);
    assert!(crate::vault_routes::CONFIRM_ACTIONS.contains(&CONFIRM), "the confirm route mints it");
}

#[test]
fn allow_runs_exactly_that_argv_once_and_the_agent_gets_the_output() {
    let _db = k2_core::db::scoped_for_test();
    let e = setup();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sr");
    let (id, card) = asked(&ws);
    let vw = view(&ws, &card);
    let what = vw["whatChanges"].as_str().unwrap();
    assert!(what.contains("tee /etc/motd 'hello world'"), "the card shows the exact command: {vw}");
    assert!(vw["consequences"].as_str().unwrap().contains("In /srv"), "{vw}");
    assert!(h.runs().is_empty(), "asking runs nothing");

    let (s, a) = allow(&e, &ws, &id, &card);
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(a["action"]["result"]["outcome"], "approved", "{a}");
    let runs = h.runs();
    assert_eq!(runs.len(), 1, "once");
    assert_eq!(runs[0].argv, argv());
    assert_eq!((runs[0].approval, runs[0].approval_ref.as_str(), runs[0].cwd.as_str()), (Approval::Card, id.as_str(), "/srv"));
    assert!(runs[0].env.is_empty() && runs[0].stdin.is_empty(), "no env, no stdin on the card path");
    assert!(runs[0].check().is_ok(), "{:?}", runs[0].check());
    let msg = row(&id).result_message.unwrap_or_default();
    assert!(msg.contains("exit code 0") && msg.contains("ran it"), "{msg}");
    // A second Allow on the same card runs nothing more.
    let (s, _) = allow(&e, &ws, &id, &card);
    assert_ne!(s, "200 OK");
    assert_eq!(h.runs().len(), 1);
    // The audit row names the card.
    let done: Vec<Value> = crate::agent_sudo::tests::rows(crate::agent_sudo::AUDIT_EVENT)
        .into_iter()
        .filter(|r| r["outcome"] == json!("done"))
        .collect();
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!((&done[0]["detail"]["approval"], &done[0]["detail"]["ref"]), (&json!("card"), &json!(id)));
}

#[test]
fn deny_expiry_and_a_missing_confirm_run_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let e = setup();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sn");
    // Deny.
    let (id, card) = asked(&ws);
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Deny" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id).state, RequestState::Denied);
    // No confirm: refused, still open.
    let (_, card2) = {
        let v = ask_ok(&ws, ACTION, json!({ "argv": "systemctl restart nginx" }));
        (id_of(&v), card_of(&v))
    };
    let (s, a) = answer_as("owner", &ws, &card2, json!({ "answer": "Allow" }));
    assert_ne!(s, "200 OK", "{a}");
    // Expired: closed before the click.
    let v = ask_ok(&ws, ACTION, json!({ "argv": "systemctl restart cron" }));
    let (id3, card3) = (id_of(&v), card_of(&v));
    crate::permission::answer::close_open(&[row(&id3)], RequestState::Expired, "time ran out");
    let (s, _) = allow(&e, &ws, &id3, &card3);
    assert_ne!(s, "200 OK");
    assert_eq!(row(&id3).state, RequestState::Expired);
    assert!(h.runs().is_empty(), "nothing ran: {:?}", h.runs());
}

#[test]
fn an_admin_is_below_the_floor_and_runs_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let e = setup();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sa");
    let admin = login("sra", Role::Admin);
    let (id, card) = asked(&ws);
    let tok = e.vault.confirm.mint(CONFIRM, Some(&id), &format!("connect:{admin}"), "local-auth");
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow", "confirmToken": tok })), "owner");
    assert!(row(&id).is_answerable(), "still open for the owner");
    assert!(h.runs().is_empty(), "nothing ran: {:?}", h.runs());
}

#[test]
fn a_fence_at_the_click_or_changed_values_run_nothing() {
    let _db = k2_core::db::scoped_for_test();
    let e = setup();
    let (h, _g) = use_host(FakeHost::new());
    let ws = seed("sz");
    // Fenced after the ask: the fence at the click decides.
    let (id, card) = asked(&ws);
    set_fence(&ws, "fence");
    let (_, a) = allow(&e, &ws, &id, &card);
    assert_ne!(row(&id).state, RequestState::Approved, "{a}");
    assert!(h.runs().is_empty());
    set_fence(&ws, "off");
    // A fenced agent can't ask at all.
    set_fence(&ws, "fence");
    let (s, v) = ask(&ws, ACTION, json!({ "argv": "ls /root" }));
    assert_ne!(s, "200 OK", "{v}");
    set_fence(&ws, "off");
    // The stored argv changed after the ask: the params hash refuses it.
    let (id, card) = asked(&ws);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let n = conn
            .execute(
                "UPDATE permission_requests SET params_json = ?2 WHERE id = ?1",
                rusqlite::params![row(&id).id.as_str(), json!({ "argv": "rm -rf /", "cwd": "/srv" }).to_string()],
            )
            .expect("tamper");
        assert_eq!(n, 1);
    }
    let (_, a) = allow(&e, &ws, &id, &card);
    assert_eq!(row(&id).state, RequestState::Stale, "{a}");
    assert!(h.runs().is_empty(), "nothing ran: {:?}", h.runs());
}

#[test]
fn a_line_argv_line_never_writes_is_refused_at_the_ask() {
    let _db = k2_core::db::scoped_for_test();
    let _e = setup();
    let (_h, _g) = use_host(FakeHost::new());
    let ws = seed("sq");
    for bad in ["ls  -l", "'ls'", "ls $(id)"] {
        let (s, v) = ask(&ws, ACTION, json!({ "argv": bad }));
        assert_eq!(s, "400 Bad Request", "{bad}: {v}");
    }
    let (s, v) = ask(&ws, ACTION, json!({ "argv": "ls", "cwd": "srv" }));
    assert_eq!(s, "400 Bad Request", "{v}");
}

#[test]
fn an_admin_agent_never_runs_a_root_command() {
    let _db = k2_core::db::scoped_for_test();
    let _e = setup();
    let (h, _g) = use_host(FakeHost::new());
    let mut params = serde_json::Map::new();
    params.insert("argv".into(), json!(rootexec::argv_line(&argv())));
    params.insert("cwd".into(), json!("/srv"));
    let ctx = Ctx { workspace_id: "ws-aa".into(), workspace_handle: "aa".into(), params };
    let who = Answerer::AdminAgent(crate::admin_agent::AdminAgentCaller::for_tests("ws-admin", "s1"));
    assert_eq!(apply(&ctx, &who, Some("any-token")), crate::admin_agent::person_only_applied());
    assert!(h.runs().is_empty(), "nothing ran: {:?}", h.runs());
}
