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

/// The card's words as `viewer` gets them with `cards` (the projection
/// every door uses: `permission::view::Seen`).
fn words_for(doc: &overlay::OverlayDoc, viewer: k2_core::permission::card::Viewer, cards: u8) -> String {
    let seen = crate::permission::view::Seen::new(viewer, cards);
    seen.doc(doc).choice.as_ref().expect("choice").prompt.clone()
}

/// None of the draft: no subject, no text, no address.
fn assert_no_draft(text: &str, who: &str) {
    for leak in ["42 EUR", "November invoice", "human@example.com", "bot@"] {
        assert!(!text.contains(leak), "{who} sees {leak}: {text}");
    }
}

/// The hash the owner's draft view of `card` carries (`choice.general.draftSha256`).
fn draft_sha(m: &Mail, card: &str) -> String {
    let doc = card_doc(m, card);
    let seen = crate::permission::view::Seen::new(k2_core::permission::card::Viewer::OwnerToken, 2);
    let view = seen.doc(&doc).into_owned();
    view.choice.and_then(|c| c.general).and_then(|g| g["draftSha256"].as_str().map(str::to_string)).expect("the draft view carries its hash")
}

/// A Member login named `name`, made in the test's own temp home: the
/// login store is `connect-users.json` under `$HOME`, so a test that adds
/// one under the process's own HOME writes into the machine's real store
/// (a developer's server, a compute job's home kept between runs), and the
/// next run in that home finds the name taken, or another test process's
/// store write drops it before `set_role`. Taking the [`TempHome`] here
/// makes that impossible to forget.
///
/// [`TempHome`]: crate::test_support::TempHome
fn member(_home: &crate::test_support::TempHome, name: &str) -> k2_core::permission::card::Viewer {
    k2_core::connect_users::add_user(name, "correct-horse-battery-staple-1").expect("add member");
    k2_core::connect_users::set_role(name, k2_core::connect_users::Role::Member).expect("member");
    crate::permission::view::viewer_of_login(name)
}

fn answer(m: &Mail, card: &str, label: &str, who: &str, shown: Option<&str>) -> CliResponse {
    answer_seen(m, card, label, who, shown, None)
}

/// [`answer`] echoing the draft's hash as the draft view served it.
fn answer_seen(m: &Mail, card: &str, label: &str, who: &str, shown: Option<&str>, draft: Option<&str>) -> CliResponse {
    let mut b = serde_json::json!({ "addr": m.handle, "id": card, "answer": label });
    if let Some(s) = shown {
        b["shownSha256"] = serde_json::json!(s);
    }
    if let Some(d) = draft {
        b["draftSha256"] = serde_json::json!(d);
    }
    dispatch_post_as("/cli/thread/answer", &HashMap::new(), b.to_string().as_bytes(), who)
}

/// The card goes up with the draft, as a general card an owner answers;
/// Approve and send schedules the message through the Approvals route as
/// that person; the card then keeps only the header and the decision; the
/// record keeps the decision and hashes, never the text. Bites: drop the
/// `on_queued` call (no card), the shrink (the body stays), or the record's
/// tier (admin/k2_card).
#[test]
fn a_held_email_gets_a_general_card_and_approving_it_schedules_it() {
    // A temp HOME: the test adds a login to the login store under it.
    let home = crate::test_support::TempHome::new();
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
    // The stored words (older clients, cards below 2, a Member, the agent,
    // pushes): a stub with no subject, text or address. Bite: put the draft
    // back in the stored prompt.
    assert!(c.prompt.contains("is waiting for approval (to 1 recipient, subject hidden)"), "{}", c.prompt);
    assert_no_draft(&c.prompt, "the stored card");
    use k2_core::permission::card::Viewer;
    assert_no_draft(&words_for(&doc, Viewer::OwnerToken, 0), "the owner on an older client (no cards)");
    let mem = member(&home, "sc-reader");
    assert_no_draft(&words_for(&doc, mem.clone(), 2), "a Member on cards=2");
    let mut v3 = serde_json::to_value(crate::permission::view::Seen::new(mem.clone(), 3).doc(&doc).as_ref()).expect("json");
    v3 = crate::card_view::view(v3, &doc, crate::card_view::Looker::Person(&mem));
    assert_eq!(v3["kind"], crate::card_view::STUB_KIND, "a Member on cards=3 gets the stub: {v3}");
    assert_no_draft(&v3.to_string(), "a Member on cards=3");
    // The owner (or an admin) on cards=2 or 3: the whole draft. Bite: drop
    // `email_draft` from `Seen::doc`.
    let admin_words = words_for(&doc, Viewer::OwnerToken, 3);
    for want in [BODY, "To: human@example.com", "Subject: November invoice", "Sends after:", "wrote it"] {
        assert!(admin_words.contains(want), "{want}: {admin_words}");
    }
    // The socket door too, for each socket's own viewer (bite: keep
    // `wire_json_for`'s permission-card-only filter).
    let frame = crate::overlay_ws::OverlayFrame {
        collection: "thread".into(),
        seq: overlay::find_thread_item(&m.conv, &card).expect("find").expect("item").seq,
        id: card.clone(),
        doc: Some(doc.clone()),
        activity: None,
        conversation_id: Some(m.conv.clone()),
        rev: 0,
    };
    let over_socket = |login: &str, cards: &str| -> String {
        let seen = crate::overlay_ws::socket_seen(&params_of(&[("cards", cards)]), false, Some(login));
        crate::overlay_ws::wire_json_for(&frame, None, &seen)
    };
    assert!(over_socket("owner", "2").contains("42 EUR"), "the owner's socket carries the draft");
    assert_no_draft(&over_socket("sc-reader", "2"), "a Member's socket");
    assert_no_draft(&over_socket("owner", "0"), "an older client's socket");
    // The push names no part of the message.
    assert_eq!(push_preview_text(k2_core::push::ThreadMsgKind::Choice, &doc), send_card::PUSH_LINE);

    // The cards=3 view the owner's clients get (the projection the routes use).
    let mut item = serde_json::to_value(&doc).expect("doc json");
    crate::card_view::decorate(&mut item, &doc, crate::card_view::Looker::Person(&k2_core::permission::card::Viewer::OwnerToken));
    assert_eq!((item["cardTier"].as_str(), item["cardKind"].as_str(), item["canAnswer"].as_bool()), (Some("general"), Some("send_confirm"), Some(true)), "{item}");
    let shown = item["shownSha256"].as_str().expect("shown").to_string();

    let r = answer_seen(&m, &card, APPROVE, "owner", Some(&shown), Some(&draft_sha(&m, &card)));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(status_of(&id), "scheduled", "decided through the Approvals route");
    assert_eq!(DbOutboundStore::default().load(&id).expect("load").expect("row").decided_by.as_deref(), Some("owner"));

    let after = card_doc(&m, &card);
    let c = after.choice.as_ref().expect("choice");
    assert_eq!(c.status, "answered");
    assert!(c.prompt.contains("approved by the owner"), "{}", c.prompt);
    assert_no_draft(&c.prompt, "the decided stored card");
    let decided_admin = words_for(&after, Viewer::OwnerToken, 2);
    assert!(!decided_admin.contains(BODY), "the decided card keeps no text, even for the owner: {decided_admin}");
    assert!(decided_admin.contains("Subject: November invoice") && decided_admin.contains("approved by the owner"), "{decided_admin}");
    assert!(send_card::open_card(&id).is_none(), "nothing waits");

    let rows = rows_for(&card);
    assert_eq!(rows.len(), 1, "one row");
    let d = &rows[0].data;
    assert_eq!((d.tier.as_str(), d.kind.as_str(), d.decision.as_str(), d.shown_confirmed), ("general", "send_confirm", "approved", 1));
    let row_json = serde_json::to_string(d).expect("row json");
    assert!(!row_json.contains("November invoice") && !row_json.contains("42 EUR"), "the record keeps no message: {row_json}");
}

/// The Steward's M1, door by door: a Member reading the Thread (GET page,
/// `thread/latest`, catch-up), with no `cards`, `cards=2` or `cards=3`,
/// gets no header and no text; the owner on cards=3 gets the draft. Bites:
/// drop `email_draft`'s admin check (the Member gets it), or put the draft
/// back in the stored prompt.
#[test]
fn every_door_gives_a_member_the_stub_and_the_owner_the_draft() {
    // A temp HOME: the test adds a login to the login store under it.
    let home = crate::test_support::TempHome::new();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("scdoor");
    let v = send(&m);
    assert!(v["card"]["card"].as_str().is_some(), "{v}");
    member(&home, "sc-door");
    let read = |login: &str, cards: Option<&str>| -> (String, String, String) {
        let mut p = params_of(&[("addr", m.handle.as_str())]);
        let mut latest = params_of(&[("addrs", m.handle.as_str())]);
        if let Some(c) = cards {
            p.insert("cards".into(), c.into());
            latest.insert("cards".into(), c.into());
        }
        let page = crate::read_routes::with_read_login(Some(login.to_string()), || dispatch("/cli/thread", &p).expect("GET thread"));
        assert_eq!(page.status, "200 OK", "{}", page.body);
        let last = crate::read_routes::with_read_login(Some(login.to_string()), || dispatch("/cli/thread/latest", &latest).expect("latest"));
        assert_eq!(last.status, "200 OK", "{}", last.body);
        let mut body = serde_json::json!({ "threads": [ { "addr": m.handle, "afterSeq": 0 } ] });
        if let Some(c) = cards {
            body["cards"] = serde_json::json!(c.parse::<u64>().expect("cards"));
        }
        let caller = if login == "owner" { crate::sidecar_routes::Caller::Owner } else { crate::sidecar_routes::Caller::Login { username: login.to_string() } };
        let catchup = super::super::catchup::handle(&HashMap::new(), body.to_string().as_bytes(), None, None, Some(&caller));
        assert_eq!(catchup.status, "200 OK", "{}", catchup.body);
        (page.body, last.body, catchup.body)
    };
    for cards in [None, Some("2"), Some("3")] {
        let (page, last, catchup) = read("sc-door", cards);
        assert_no_draft(&page, &format!("a Member's GET page, cards={cards:?}"));
        assert_no_draft(&last, &format!("a Member's thread/latest, cards={cards:?}"));
        assert_no_draft(&catchup, &format!("a Member's catch-up, cards={cards:?}"));
    }
    let (page, _, catchup) = read("owner", Some("3"));
    assert!(page.contains("42 EUR") && page.contains("November invoice"), "the owner's page carries the draft: {page}");
    assert!(catchup.contains("42 EUR"), "the owner's catch-up carries the draft: {catchup}");
    let (page, last, _) = read("owner", None);
    assert_no_draft(&page, "the owner on an older client (no cards)");
    assert_no_draft(&last, "the owner's thread/latest on an older client");
}

/// The Steward's M2: a reply to the email card quotes a fixed placeholder,
/// never the card's words, and a part of it can't be quoted (that would
/// say whether words are on the card). Bites: drop the action-card branch
/// of `quote_of`, or the part refusal.
#[test]
fn a_reply_to_the_email_card_quotes_only_a_placeholder() {
    let _home_lock = crate::test_support::lock_home();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("screply");
    let v = send(&m);
    let card = v["card"]["card"].as_str().expect("card").to_string();
    let seq = overlay::find_thread_item(&m.conv, &card).expect("find").expect("item").seq;
    let post = |extra: serde_json::Value| {
        let mut b = serde_json::json!({ "addr": m.handle, "text": "Looks fine to me", "via": "compose", "replyTo": format!("#{seq}") });
        if let (Some(o), Some(e)) = (b.as_object_mut(), extra.as_object()) {
            for (k, val) in e {
                o.insert(k.clone(), val.clone());
            }
        }
        dispatch_post_as("/cli/thread/post", &HashMap::new(), b.to_string().as_bytes(), "owner")
    };
    let r = post(serde_json::json!({}));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let id = json_body(&r)["id"].as_str().expect("id").to_string();
    let stored = overlay::get_thread_doc(&m.conv, &id).expect("doc").expect("the reply");
    let text = stored.body.clone().unwrap_or_default();
    assert!(text.contains(crate::overlay_routes::reply_to::EMAIL_CARD_QUOTE), "{text}");
    assert!(!text.contains("waiting for approval") && !text.contains("42 EUR"), "the reply quotes nothing of the card: {text}");
    for part in ["November", "42 EUR", "email approval"] {
        let r = post(serde_json::json!({ "replyQuote": part }));
        assert_error_code(&r, "400 Bad Request", "reply_part_not_allowed");
    }
}

/// Approved on the card but the send fails (no mail server here): the
/// message is no longer waiting, so the card closes saying so instead of
/// staying answerable. Bite: drop the `on_decided` call after a refused
/// route in `run_card`.
#[test]
fn a_failed_send_closes_the_card() {
    let _home_lock = crate::test_support::lock_home();
    let _mail = crate::mail::mail_server_test_lock();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("DELETE FROM mail_server WHERE id = 1", []).expect("no mail server");
    }
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("scfail");
    let body = serde_json::json!({ "project": m.path, "to": "human@example.com", "subject": "November invoice", "body": BODY });
    let r = crate::mail::routes_send::handle_send(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_body(&r);
    let id = v["id"].as_str().expect("id").to_string();
    let card = v["card"]["card"].as_str().expect("card").to_string();
    let r = answer_seen(&m, &card, APPROVE, "owner", None, Some(&draft_sha(&m, &card)));
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert_eq!(status_of(&id), "failed");
    let c = card_doc(&m, &card).choice.expect("choice");
    assert_ne!(c.status, "pending", "the card closed");
    assert!(c.prompt.contains("sending it failed"), "{}", c.prompt);
}

/// The Steward's last item: Approve and send needs proof the draft was
/// shown. The stub carries no hash and an Approve without it (an older
/// client) is refused, as is a wrong or old hash; Deny works from the stub;
/// the draft view's hash approves. Bites: drop the `require_seen` check in
/// the answer route, or serve the hash to the stub.
#[test]
fn approve_needs_the_draft_shown_and_deny_does_not() {
    // A temp HOME: the test adds a login to the login store under it.
    let home = crate::test_support::TempHome::new();
    let _mail = crate::mail::mail_server_test_lock();
    k2_core::permission::gate::set_tiers_switch(true);
    let m = mail_ws("scseen");
    let v = send(&m);
    let id = v["id"].as_str().expect("id").to_string();
    let card = v["card"]["card"].as_str().expect("card").to_string();
    let doc = card_doc(&m, &card);
    let stub_json = serde_json::to_string(&doc).expect("json");
    assert!(!stub_json.contains("draftSha256") && !stub_json.contains("\"sha\""), "the stub carries no hash: {stub_json}");
    let member_view = crate::permission::view::Seen::new(member(&home, "sc-seen"), 2).doc(&doc).into_owned();
    assert!(!serde_json::to_string(&member_view).expect("json").contains("draftSha256"), "a Member's view carries no hash");

    let not_shown = |r: &CliResponse| {
        assert_error_code(r, "409 Conflict", "email_not_shown");
        assert!(json_body(r)["error"]["hint"].as_str().expect("hint").contains("to read it first"), "{}", r.body);
    };
    not_shown(&answer(&m, &card, APPROVE, "owner", None));
    not_shown(&answer_seen(&m, &card, APPROVE, "owner", None, Some(&"0".repeat(64))));
    let old = draft_sha(&m, &card);
    {
        // The message changes (the owner's always-BCC rule): the old hash
        // no longer matches.
        let store = DbOutboundStore::default();
        let mut msg = store.load_message(&id).expect("message");
        msg.policy_bcc.push("audit@example.com".into());
        store.update_blind_copies(&id, &msg).expect("change");
    }
    not_shown(&answer_seen(&m, &card, APPROVE, "owner", None, Some(&old)));
    assert_eq!(status_of(&id), "pending", "nothing was decided");

    // Deny from the stub (no hash) works.
    let r = answer(&m, &card, DENY, "owner", None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(status_of(&id), "denied");

    // A fresh email: the draft view's hash approves it.
    let v = send(&m);
    let id2 = v["id"].as_str().expect("id").to_string();
    let card2 = v["card"]["card"].as_str().expect("card").to_string();
    let r = answer_seen(&m, &card2, APPROVE, "owner", None, Some(&draft_sha(&m, &card2)));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(status_of(&id2), "scheduled");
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
    assert!(c.prompt.contains("denied by the owner"), "{}", c.prompt);
    assert_no_draft(&c.prompt, "the denied stored card");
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
    assert!(c.prompt.contains("nobody decided it within 7 days"), "{}", c.prompt);
    assert_no_draft(&c.prompt, "the expired stored card");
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

    let r = answer_seen(&m, &card, APPROVE, "owner", None, Some(&draft_sha(&m, &card)));
    assert_eq!(r.status, "409 Conflict", "{}", r.body);
    assert!(json_body(&r)["error"]["hint"].as_str().expect("hint").contains("changed after this card was shown"), "{}", r.body);
    assert_eq!(status_of(&id), "pending", "nothing was decided");
    assert_ne!(card_doc(&m, &card).choice.expect("choice").status, "pending", "the old card is gone");
    let fresh = send_card::open_card(&id).expect("a new card");
    assert_ne!(fresh.card_id, card);
    let fresh_doc = card_doc(&m, &fresh.card_id);
    assert!(fresh_doc.choice.as_ref().expect("choice").prompt.contains("to 2 recipients"), "the new card counts the copy");
    assert!(words_for(&fresh_doc, k2_core::permission::card::Viewer::OwnerToken, 2).contains("audit@example.com"), "the owner sees the change");
}

/// Ruling A: an App guest never sees the draft, with or without
/// `cards=3`, and can't answer; a Member can't either. Bites: let a guest
/// see the card under `cards=3` (`stubbed`), or let a Member answer.
#[test]
fn app_guests_and_members_never_decide_and_guests_never_see_the_draft() {
    // A temp HOME: the test adds a login to the login store under it.
    let _home = crate::test_support::TempHome::new();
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
        let who = crate::caller_who::Who::Agent { project_id: m.project_id.clone(), session_id: format!("sess-{}", &m.project_id[..8]) };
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
