//! `sew.owner-handoff`: a Manage-Sew agent asks, only the Owner answers
//! (a click since 0.47.0: the owner's role decides), and the one-time link
//! reaches the person who allowed it, never the agent.

use k2_core::connect_users::Role;
use k2_core::permission::request::RequestState;
use serde_json::json;

use super::super::held::tests::{answer_as, ask, ask_ok, below_floor, card_of, last_turn, login, row, seed, view};
use super::test_seams::{APP_URL, CONFIRM};
use super::*;

const URL: &str = "https://chat.box.k2.dev";

/// Sew's app URL for this thread; cleared on drop.
struct Sew;
impl Sew {
    fn set() -> Sew {
        APP_URL.with(|c| *c.borrow_mut() = Some(URL.to_string()));
        Sew
    }
}
impl Drop for Sew {
    fn drop(&mut self) {
        APP_URL.with(|c| *c.borrow_mut() = None);
        CONFIRM.with(|c| *c.borrow_mut() = None);
    }
}

/// An answer as the dispatcher tags it (`loopback` | `lan` | `tunnel`).
fn local<T>(ingress: &str, f: impl FnOnce() -> T) -> T {
    crate::permission::answer::with_ingress(ingress, f)
}

fn confirm(token: &str, request: &str, stamp: &str) {
    CONFIRM.with(|c| *c.borrow_mut() = Some((token.into(), request.into(), stamp.into())));
}

#[test]
fn the_card_is_registered_owner_only_as_a_click_with_the_hc2_note() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find("sew.owner-handoff").expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.spec.floor, Floor::Owner);
    assert_eq!(r.spec.proof, Proof::Click, "0.47.0: the owner's click is the decision");
    assert!(r.spec.words.consequences.contains("promoting someone to install owner or admin lifts their chat bans"));
    assert!(crate::routes::route_policy::lookup(HANDOFF_ROUTE).and_then(|x| x.post).is_some(), "{HANDOFF_ROUTE} has a POST row");
}

#[test]
fn only_a_manage_sew_agent_asks_and_only_with_an_app_url() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("sewho");
    let (s, v) = ask(&ws, "sew.owner-handoff", json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("chat_manage_off")), "{v}");
    k2_core::workspace::settings::set_agents_can_manage_chat(&ws.id, true).unwrap();
    let (s, v) = ask(&ws, "sew.owner-handoff", json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "no Sew app URL yet: {v}");
    let _sew = Sew::set();
    ask_ok(&ws, "sew.owner-handoff", json!({}));
    // The agent itself never gets the handoff: the route refuses its passport.
    let agent = crate::vault::actor::VaultCaller {
        actor: k2_vault::Actor::Agent(k2_vault::AgentActor { workspace_id: ws.id.clone(), session_id: Some("s1".into()), shell: false, vault_manage: true }),
        channel: crate::vault::actor::Channel::Plain,
        session_id: Some("s1".into()),
    };
    let r = crate::chat_pass::mint::handle_owner_handoff_with(
        "loopback",
        Ok(agent),
        br#"{"confirmToken":"k2vc_x"}"#,
        crate::chat_pass::keyring::now(),
        &|_t: &str, _s: &str| Ok("local-auth".to_string()),
        &crate::chat_pass::ratelimit::HANDOFFS,
        &crate::chat_pass::handoff::CODES,
    );
    let body: serde_json::Value = serde_json::from_str(&r.response.body).unwrap();
    assert_eq!((r.response.status, &body["error"]["code"]), ("403 Forbidden", &json!("owner_only")), "{body}");
}

#[test]
fn the_owner_allows_and_the_link_goes_to_them_never_to_the_agent() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _sew = Sew::set();
    let ws = seed("sewok");
    k2_core::workspace::settings::set_agents_can_manage_chat(&ws.id, true).unwrap();
    let v = ask_ok(&ws, "sew.owner-handoff", json!({}));
    let id = v["id"].as_str().expect("id").to_string();
    let card = card_of(&v);
    let vw = view(&ws, &card);
    assert_eq!(vw["proof"]["kind"], json!("click"), "{vw}");
    assert!(vw.to_string().contains("lifts their chat bans"), "{vw}");

    // An Admin is below the floor; so is a Member.
    let admin = login("sewad", Role::Admin);
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow" })), "owner");
    assert!(row(&id).is_answerable(), "nothing decided");

    // Through the tunnel (Connect, a phone): refused, nothing minted, still open.
    let (s, a) = local("tunnel", || answer_as("owner", &ws, &card, json!({ "answer": "Allow" })));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("loopback_only")), "{a}");
    assert!(a["error"]["hint"].as_str().unwrap().starts_with(&format!("Open this from {PRODUCT_NAME} on the server's own computer")), "{a}");
    assert!(a.get("forYou").is_none(), "{a}");
    assert!(row(&id).is_answerable(), "the request stays open");

    // The owner's click on the box (no confirm since 0.47.0): the link is
    // theirs. Bite: put the token check back in `mint` and this answers 403.
    let (s, a) = local("loopback", || answer_as("owner", &ws, &card, json!({ "answer": "Allow" })));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id).state, RequestState::Approved);
    let open = a["forYou"]["openUrl"].as_str().unwrap_or_else(|| panic!("no link for the owner: {a}")).to_string();
    let code = open.strip_prefix(&format!("{URL}/k2/owner-handoff#code=")).unwrap_or_else(|| panic!("{open}")).to_string();
    assert!(code.starts_with("k2sho_"), "{open}");
    assert_eq!(a["forYou"]["expiresInMs"], json!(60_000));

    // The agent's turn, the card and the stored request never carry it.
    let turn = last_turn(&ws);
    assert!(turn.contains("approved") && turn.contains("never gets it"), "{turn}");
    for (what, text) in [("turn", turn), ("card", view(&ws, &card).to_string()), ("row", format!("{:?}", row(&id))), ("result", a["action"].to_string())] {
        assert!(!text.contains(&code) && !text.contains("owner-handoff#code"), "the {what} leaks the link: {text}");
    }
    // One-time: it redeems once.
    let now = crate::chat_pass::keyring::now();
    assert!(crate::chat_pass::handoff::CODES.redeem(&code, now).is_ok());
    assert!(crate::chat_pass::handoff::CODES.redeem(&code, now).is_err(), "single use");
}

// ── sew.rollback-data-loss (Rosson 2026-10-28) ───────────────────────

use super::test_seams::{PLAN, RAN};

/// The rollback plan for this thread; cleared (with the runs) on drop.
struct Plan;
impl Plan {
    fn set() -> Plan {
        PLAN.with(|c| {
            *c.borrow_mut() = Some(Ok(json!({"from": "0.5.0", "to": "0.3.1", "bundle": "20261028T230805Z", "since": "2026-10-28 23:08 UTC"})))
        });
        RAN.with(|c| c.borrow_mut().clear());
        Plan
    }
}
impl Drop for Plan {
    fn drop(&mut self) {
        PLAN.with(|c| *c.borrow_mut() = None);
        RAN.with(|c| c.borrow_mut().clear());
        CONFIRM.with(|c| *c.borrow_mut() = None);
    }
}

#[test]
fn the_rollback_card_is_owner_only_with_its_own_confirm_and_says_what_is_lost() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find("sew.rollback-data-loss").expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.spec.floor, Floor::Owner);
    assert_eq!(r.spec.proof, Proof::SettingsConfirm { action: ConfirmAction::SewRollbackDataLoss });
    assert_eq!(ConfirmAction::SewRollbackDataLoss.as_str(), crate::sew::supervisor::CONFIRM_ROLLBACK_DATA_LOSS);
    assert!(r.spec.words.consequences.starts_with("Chat written since {since} will be lost from the live chat; a backup of it is kept."));
    assert_eq!(
        r.spec.walls[0].matches,
        WallMatch::Code { status: 403, code: crate::sew::routes::ROLLBACK_NEEDS_PERSON }
    );
    assert!(crate::routes::route_policy::lookup(ROLLBACK_ROUTE).and_then(|x| x.post).is_some(), "{ROLLBACK_ROUTE} has a POST row");
}

#[test]
fn a_manage_sew_agent_asks_and_the_owner_rolls_back_with_k2s_words() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _plan = Plan::set();
    let ws = seed("sewrb");
    let (s, v) = ask(&ws, "sew.rollback-data-loss", json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("chat_manage_off")), "{v}");
    k2_core::workspace::settings::set_agents_can_manage_chat(&ws.id, true).unwrap();
    // Values are K2's: an agent can't put its own words on the card.
    let (s, v) = ask(&ws, "sew.rollback-data-loss", json!({"since": "nothing"}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
    let v = ask_ok(&ws, "sew.rollback-data-loss", json!({}));
    let id = v["id"].as_str().expect("id").to_string();
    let card = card_of(&v);
    let vw = view(&ws, &card);
    assert_eq!(vw["proof"], json!({ "kind": "confirm", "action": "sew-rollback-data-loss", "secretId": id }));
    let text = vw.to_string();
    assert!(
        text.contains("Chat written since 2026-10-28 23:08 UTC will be lost from the live chat; a backup of it is kept."),
        "{text}"
    );
    assert!(text.contains("from 0.5.0 to 0.3.1"), "{text}");

    // An Admin is below the floor; the owner without a confirm, or with one
    // for another request: nothing runs.
    let admin = login("sewrbad", Role::Admin);
    below_floor(answer_as(&admin, &ws, &card, json!({ "answer": "Allow", "confirmToken": "k2vc_a" })), "owner");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow" }));
    assert_eq!((s.as_str(), &a["error"]["code"]), ("403 Forbidden", &json!("vault_confirm_required")), "{a}");
    confirm("k2vc_o", "perm_other", "owner");
    let (s, _) = answer_as("owner", &ws, &card, json!({ "answer": "Allow", "confirmToken": "k2vc_o" }));
    assert_eq!(s, "403 Forbidden");
    assert!(RAN.with(|c| c.borrow().is_empty()), "nothing ran");
    assert!(row(&id).is_answerable());

    // The owner, confirmed for this request: it rolls back to the plan's bundle.
    confirm("k2vc_o2", &id, "owner");
    let (s, a) = answer_as("owner", &ws, &card, json!({ "answer": "Allow", "confirmToken": "k2vc_o2" }));
    assert_eq!(s, "200 OK", "{a}");
    assert_eq!(row(&id).state, RequestState::Approved);
    assert_eq!(RAN.with(|c| c.borrow().clone()), vec!["20261028T230805Z".to_string()]);
    let turn = last_turn(&ws);
    assert!(turn.contains("rolling back to 0.3.1") && turn.contains(&format!("{PRODUCT_NAME} backs it up first")), "{turn}");
}

#[test]
fn without_a_rollback_point_the_card_is_not_offered() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let _plan = Plan::set();
    PLAN.with(|c| *c.borrow_mut() = Some(Err("K2 has no backup of Sew 0.3.1 from before the upgrade".into())));
    let ws = seed("sewrbx");
    k2_core::workspace::settings::set_agents_can_manage_chat(&ws.id, true).unwrap();
    let (s, v) = ask(&ws, "sew.rollback-data-loss", json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("400 Bad Request", &json!("bad_params")), "{v}");
}

// ── sew.recording-enable (0.46.11 K-a) ──────────────────────────────────

#[test]
fn the_recording_card_is_registered_admin_floor_as_a_click() {
    let _db = k2_core::db::scoped_for_test();
    let r = super::super::find("sew.recording-enable").expect("registered");
    k2_core::permission::catalog::validate(r.spec).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.spec.floor, Floor::Admin, "an Owner or an Admin answers (Rosson Q5)");
    assert_eq!(r.spec.proof, Proof::Click, "0.47.0: the Allow is the decision (Rosson 12-05)");
    assert_eq!(r.spec.walls[0].route_prefix, crate::sew::recording::ENABLE_ROUTE);
    assert!(matches!(r.spec.walls[0].matches, WallMatch::Code { status: 403, code: "person_only" }));
    // 0.46.18 (HR-12): an agent's `policy set enabled on` asks here too.
    assert_eq!(r.spec.walls.len(), 2);
    assert_eq!(r.spec.walls[1].route_prefix, crate::sew::recording_settings::POLICY);
    assert!(matches!(r.spec.walls[1].matches, WallMatch::Code { status: 403, code: "person_only" }));
    assert!(r.spec.words.consequences.contains("only for people who consent"), "{}", r.spec.words.consequences);
    assert!(r.spec.words.consequences.contains("never deletes recordings"));
    let row = crate::routes::route_policy::lookup(RECORDING_ROUTE).and_then(|x| x.post).expect("a POST row");
    assert_eq!(row, crate::routes::route_policy::Floor::Admin);
}

/// Only a Manage-Sew agent asks, and while this server's Sew can't record
/// (0.8.x: no `app_recording`) the card is unavailable, not a dead button.
#[test]
fn the_recording_card_is_unavailable_until_sew_reports_app_recording() {
    let _db = k2_core::db::scoped_for_test();
    let _home = crate::test_support::TempHome::new();
    let ws = seed("sewrec");
    let (s, v) = ask(&ws, "sew.recording-enable", json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("chat_manage_off")), "{v}");
    k2_core::workspace::settings::set_agents_can_manage_chat(&ws.id, true).unwrap();
    let (s, v) = ask(&ws, "sew.recording-enable", json!({}));
    assert_eq!((s.as_str(), &v["error"]["code"]), ("409 Conflict", &json!("sew_feature_missing")), "{v}");
}

/// The rollback card's refusal and done messages name the product from
/// the brand, never a typed-out K2 in another brand's build.
#[test]
fn rollback_messages_name_the_brand_product() {
    let done = rollback_started("1.2.0", "1.3.0");
    for msg in [NO_ROLLBACK_POINT, done.as_str()] {
        assert!(msg.contains(k2_core::brand::PRODUCT_NAME), "no product name in: {msg}");
        if k2_core::brand::PRODUCT_NAME != "K2" {
            assert!(!msg.contains("K2"), "a typed-out K2 in: {msg}");
        }
    }
    assert_eq!(NO_ROLLBACK_POINT, format!("{} has no rollback point for Sew", k2_core::brand::PRODUCT_NAME));
    assert_eq!(
        done,
        format!(
            "Sew is rolling back to 1.2.0 (chat written since 1.3.0 leaves the live chat; {} backs it up first). {} hostchat status shows when it's done.",
            k2_core::brand::PRODUCT_NAME,
            k2_core::brand::CLI_NAME
        )
    );
}
