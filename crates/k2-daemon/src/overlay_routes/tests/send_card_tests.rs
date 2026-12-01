//! The email approval card end to end (prd-permission-card-tiers-v1 §2.5
//! `send_confirm`, 0.46.20; the Steward's rulings A, B, C): an agent's
//! held email gets one general card on its main Thread; the card and
//! Settings → Approvals settle each other; a decided card keeps only its
//! header; App guests never see the draft; a changed message is never
//! approved from the old card; one approval card per message.
//!
//! The sends are scheduled (`sendIn`), so an approve schedules them and no
//! mail server is dialled.

use super::*;
use crate::mail::send::{DbOutboundStore, OutboundStore};
use crate::mail::send_card::{self, APPROVE, DENY};
use k2_core::card_answers::{self as ca, Filter};

const BODY: &str = "The invoice for November is attached in words only: 42 EUR.";

struct Mail {
    handle: String,
    project_id: String,
    conv: String,
    path: String,
}

fn mail_ws(tag: &str) -> Mail {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let path: String = conn.query_row("SELECT path FROM projects WHERE id = ?1", params![project_id], |r| r.get(0)).expect("path");
    let domain = format!("{handle}.example");
    conn.execute(
        "INSERT INTO mail_domains (id, domain, send_mode, status, created_at) VALUES (?1, ?2, 'direct', 'verified', 100)",
        params![uuid::Uuid::new_v4().to_string(), domain],
    )
    .expect("domain");
    conn.execute(
        "INSERT INTO mail_addresses (id, address, domain_id, stalwart_account_id, owner_project_id, status, created_at) \
         VALUES (?1, ?2, 'dom-x', 'acc-1', ?3, 'active', 100)",
        params![uuid::Uuid::new_v4().to_string(), format!("bot@{domain}"), project_id],
    )
    .expect("address");
    conn.execute("UPDATE projects SET mail_agent_send = 'approval' WHERE id = ?1", params![project_id]).expect("approval mode");
    Mail { handle, project_id, conv, path }
}

/// The agent sends (held for approval, scheduled in 2 hours).
fn send(m: &Mail) -> serde_json::Value {
    let body = serde_json::json!({ "project": m.path, "to": "human@example.com", "subject": "November invoice", "body": BODY, "sendIn": "2h" });
    let r = crate::mail::routes_send::handle_send(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_body(&r);
    assert_eq!(v["status"], "pending_approval", "{v}");
    v
}

fn card_doc(m: &Mail, card: &str) -> overlay::OverlayDoc {
    overlay::get_thread_doc(&m.conv, card).expect("doc").expect("card")
}

fn status_of(id: &str) -> String {
    DbOutboundStore::default().load(id).expect("load").expect("row").status
}

fn rows_for(card: &str) -> Vec<ca::Row> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ca::page(&conn, &Filter { limit: 500, ..Default::default() }).expect("page").into_iter().filter(|r| r.data.card_id.as_deref() == Some(card)).collect()
}

fn answer(m: &Mail, card: &str, label: &str, who: &str, shown: Option<&str>) -> CliResponse {
    let mut b = serde_json::json!({ "addr": m.handle, "id": card, "answer": label });
    if let Some(s) = shown {
        b["shownSha256"] = serde_json::json!(s);
    }
    dispatch_post_as("/cli/thread/answer", &HashMap::new(), b.to_string().as_bytes(), who)
}

fn page_as_owner(m: &Mail) -> serde_json::Value {
    let mut p = params_of(&[("addr", m.handle.as_str())]);
    p.insert("cards".into(), "3".into());
    json_body(&dispatch("/cli/thread", &p).expect("GET thread"))
}

/// The card goes up with the draft, as a general card an owner answers;
/// Approve and send schedules the message through the Approvals route as
/// that person; the card then keeps only the header and the decision; the
/// record keeps the decision and hashes, never the text. Bites: drop the
/// `on_queued` call (no card), the shrink (the body stays), or the record's
/// tier (admin/k2_card).
#[test]
fn a_held_email_gets_a_general_card_and_approving_it_schedules_it() {
    let _home_lock = crate::test_support::lock_home();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("sc");
    let v = send(&m);
    let id = v["id"].as_str().expect("id").to_string();
    let card = v["card"]["card"].as_str().unwrap_or_else(|| panic!("the send names its card: {v}")).to_string();
    assert!(v["hint"].as_str().expect("hint").contains("the card on your Thread"), "{v}");

    let doc = card_doc(&m, &card);
    let c = doc.choice.as_ref().expect("choice");
    assert_eq!(c.action.as_ref().map(|a| a.id.as_str()), Some(send_card::ACTION));
    assert_eq!(c.general.as_ref().and_then(|g| g["kind"].as_str()), Some(send_card::KIND));
    assert_eq!(c.options.iter().map(|o| o.label.as_str()).collect::<Vec<_>>(), vec![APPROVE, DENY]);
    for want in [BODY, "To: human@example.com", "Subject: November invoice", "Sends after:", "wrote it"] {
        assert!(c.prompt.contains(want), "{want}: {}", c.prompt);
    }
    // The push names no part of the message.
    assert_eq!(push_preview_text(k2_core::push::ThreadMsgKind::Choice, &doc), send_card::PUSH_LINE);

    let page = page_as_owner(&m);
    let item = page["items"].as_array().expect("items").iter().find(|i| i["id"] == card.as_str()).expect("the card").clone();
    assert_eq!((item["doc"]["cardTier"].as_str(), item["doc"]["cardKind"].as_str(), item["doc"]["canAnswer"].as_bool()), (Some("general"), Some("send_confirm"), Some(true)), "{item}");
    let shown = item["doc"]["shownSha256"].as_str().expect("shown").to_string();

    let r = answer(&m, &card, APPROVE, "owner", Some(&shown));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(status_of(&id), "scheduled", "decided through the Approvals route");
    assert_eq!(DbOutboundStore::default().load(&id).expect("load").expect("row").decided_by.as_deref(), Some("owner"));

    let after = card_doc(&m, &card);
    let c = after.choice.as_ref().expect("choice");
    assert_eq!(c.status, "answered");
    assert!(!c.prompt.contains(BODY), "the decided card keeps no text: {}", c.prompt);
    assert!(c.prompt.contains("approved by the owner") && c.prompt.contains("Subject: November invoice"), "{}", c.prompt);
    assert!(send_card::open_card(&id).is_none(), "nothing waits");

    let rows = rows_for(&card);
    assert_eq!(rows.len(), 1, "one row");
    let d = &rows[0].data;
    assert_eq!((d.tier.as_str(), d.kind.as_str(), d.decision.as_str(), d.shown_confirmed), ("general", "send_confirm", "approved", 1));
    let row_json = serde_json::to_string(d).expect("row json");
    assert!(!row_json.contains("November invoice") && !row_json.contains("42 EUR"), "the record keeps no message: {row_json}");
}

/// Denied in Settings: the card closes as denied and keeps no text; the
/// 7-day auto-deny closes another one the same way. Bite: drop the
/// `on_decided` call from the outbound store's transition.
#[test]
fn a_decision_in_settings_closes_the_card() {
    let _home_lock = crate::test_support::lock_home();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("scset");
    let v = send(&m);
    let id = v["id"].as_str().expect("id").to_string();
    let card = v["card"]["card"].as_str().expect("card").to_string();
    let r = crate::mail::routes_send::handle_approvals_deny(serde_json::json!({ "id": id, "note": "not this month" }).to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let c = card_doc(&m, &card).choice.expect("choice");
    assert_eq!((c.status.as_str(), c.answer.as_deref()), ("answered", Some(DENY)));
    assert!(!c.prompt.contains(BODY) && c.prompt.contains("denied by the owner"), "{}", c.prompt);
    // Answering it now changes nothing.
    let r = answer(&m, &card, APPROVE, "owner", None);
    assert_ne!(r.status, "200 OK", "{}", r.body);
    assert_eq!(status_of(&id), "denied");

    // The auto-deny after 7 days.
    let v = send(&m);
    let id2 = v["id"].as_str().expect("id").to_string();
    let card2 = v["card"]["card"].as_str().expect("card").to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE mail_outbound SET updated_at = updated_at - 8 * 86400 WHERE id = ?1", params![id2]).expect("age it");
    }
    crate::mail::send::auto_deny_expired(overlay::now_secs());
    assert_eq!(status_of(&id2), "denied");
    let c = card_doc(&m, &card2).choice.expect("choice");
    assert_ne!(c.status, "pending");
    assert!(!c.prompt.contains(BODY) && c.prompt.contains("nobody decided it within 7 days"), "{}", c.prompt);
}

/// A message changed after the card went up (the owner's always-BCC rule
/// added a copy) is never approved from the old card: nothing is decided
/// and a new card shows it as it is. Bite: drop the hash check in
/// `run_card`.
#[test]
fn a_changed_message_is_never_approved_from_the_old_card() {
    let _home_lock = crate::test_support::lock_home();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("scchg");
    let v = send(&m);
    let id = v["id"].as_str().expect("id").to_string();
    let card = v["card"]["card"].as_str().expect("card").to_string();
    let store = DbOutboundStore::default();
    let mut msg = store.load_message(&id).expect("message");
    msg.policy_bcc.push("audit@example.com".into());
    store.update_blind_copies(&id, &msg).expect("change the blind copies");

    let r = answer(&m, &card, APPROVE, "owner", None);
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(json_body(&r)["error"]["hint"].as_str().expect("hint").contains("changed after this card was shown"), "{}", r.body);
    assert_eq!(status_of(&id), "pending", "nothing was decided");
    assert_ne!(card_doc(&m, &card).choice.expect("choice").status, "pending", "the old card is gone");
    let fresh = send_card::open_card(&id).expect("a new card");
    assert_ne!(fresh.card_id, card);
    assert!(card_doc(&m, &fresh.card_id).choice.expect("choice").prompt.contains("audit@example.com"), "the new card shows the change");
}

/// Ruling A: an App guest never sees the draft, with or without
/// `cards=3`, and can't answer; a Member can't either. Bites: let a guest
/// see the card under `cards=3` (`stubbed`), or let a Member answer.
#[test]
fn app_guests_and_members_never_decide_and_guests_never_see_the_draft() {
    let _home_lock = crate::test_support::lock_home();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("scapp");
    let v = send(&m);
    let card = v["card"]["card"].as_str().expect("card").to_string();
    let pass = SkinPass {
        id: format!("t-{}", uuid::Uuid::new_v4()),
        principal_id: Some("p-guest-1".into()),
        username: "dana-guest".into(),
        caps: vec![k2_core::skin::CAP_THREAD_READ.into(), k2_core::skin::CAP_THREAD_POST.into()],
        rooms: vec![m.project_id.clone()],
        session: true,
        room_policy: [(m.project_id.clone(), vec![k2_core::skin::CAP_THREAD_READ.to_string(), k2_core::skin::CAP_THREAD_POST.to_string()])].into_iter().collect(),
        app: "shop".into(),
        room_paths: Default::default(),
        expires_at: None,
        chat: false,
    };
    for cards in ["", "3"] {
        let mut p = params_of(&[("addr", m.handle.as_str())]);
        if !cards.is_empty() {
            p.insert("cards".into(), cards.into());
        }
        let page = with_request_skin(Some(pass.clone()), || json_body(&dispatch("/cli/thread", &p).expect("GET thread")));
        let text = page.to_string();
        assert!(!text.contains("42 EUR") && !text.contains("November invoice"), "cards={cards}: the guest sees the draft: {text}");
    }
    let r = with_request_skin(Some(pass.clone()), || post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": m.handle, "id": card, "answer": APPROVE })));
    assert_eq!(r.status, "403 Forbidden", "{}", r.body);
    k2_core::connect_users::add_user("sc-member", "correct-horse-battery-staple-1").expect("add member");
    let r = answer(&m, &card, APPROVE, "sc-member", None);
    assert_error_code(&r, "403 Forbidden", "action_card_person_only");
    assert_eq!(status_of(v["id"].as_str().expect("id")), "pending");
}

/// No card with the tiers off, or with the agent's general cards off
/// (Settings alone decides it then). Bite: drop `eligible`'s switch checks.
#[test]
fn no_card_without_the_general_switches() {
    let _home_lock = crate::test_support::lock_home();
    let _mail = crate::mail::mail_server_test_lock();
    let m = mail_ws("scoff");
    let v = send(&m);
    assert!(v.get("card").is_none(), "tiers off: no card: {v}");
    k2_core::permission::gate::set_tiers_switch(true);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET agents_can_ask_person = 0 WHERE id = ?1", params![m.project_id]).expect("general off");
    }
    let v = send(&m);
    assert!(v.get("card").is_none(), "the agent's general cards off: no card: {v}");
}

/// Ruling C: one approval card per message. With the email card waiting,
/// the agent's `mail.approve` ask is refused; with an admin card waiting,
/// no email card goes up. Bites: drop either check.
#[test]
fn one_approval_card_per_message() {
    let _home_lock = crate::test_support::lock_home();
    // It opens a permission request: its own database (the pending cap).
    let _db = k2_core::db::scoped_for_test();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("scone");
    let ask = |msg: &str| {
        let who = crate::compute_routes::Who::Agent { project_id: m.project_id.clone(), session_id: format!("sess-{}", &m.project_id[..8]) };
        let body = serde_json::json!({ "action": "mail.approve", "params": { "message": msg }, "why": "The owner asked me to send it today" });
        let r = crate::permission::routes::handle_gated(crate::permission::routes::REQUEST, &who, true, body.to_string().as_bytes(), &HashMap::new());
        (r.status.to_string(), json_body(&r))
    };
    let v = send(&m);
    let id = v["id"].as_str().expect("id").to_string();
    assert!(send_card::open_card(&id).is_some());
    let (s, r) = ask(&id);
    assert_eq!((s.as_str(), r["error"]["code"].as_str()), ("400 Bad Request", Some("bad_params")), "{r}");
    assert!(r["error"]["hint"].as_str().expect("hint").contains("already has its card on your Thread"), "{r}");

    // An admin card first (sent with the tiers off), then no email card.
    k2_core::permission::gate::set_tiers_switch(false);
    let v = send(&m);
    let id2 = v["id"].as_str().expect("id").to_string();
    let (s, r) = ask(&id2);
    assert_eq!(s, "200 OK", "{r}");
    k2_core::permission::gate::set_tiers_switch(true);
    assert!(send_card::on_queued(&id2).is_none(), "an admin card waits for it: no email card");
    assert!(send_card::open_card(&id2).is_none());
}
