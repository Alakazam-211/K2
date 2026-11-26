//! Permission card tiers on the Thread routes (prd-permission-card-tiers-v1):
//! the general gate (T-GATE-1, 3, 4), the answer record's rows on the
//! choice and secret paths (T-AUD-1, 2, 6, 8) and sample cards.

use super::*;
use k2_core::card_answers::{self as ca, Filter};

fn room(prefix: &str) -> (String, String) {
    let handle = format!("{prefix}{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    (handle, project_id)
}

fn ask(project_id: &str, handle: &str) -> CliResponse {
    post_json(
        "/cli/thread/ask",
        &passport_params(project_id, handle),
        serde_json::json!({ "addr": handle, "prompt": "Ship it?", "options": "Ship;Wait", "allow_custom": true }),
    )
}

fn rows_for(card: &str) -> Vec<ca::Row> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ca::page(&conn, &Filter { limit: 500, ..Default::default() })
        .expect("page")
        .into_iter()
        .filter(|r| r.data.card_id.as_deref() == Some(card))
        .collect()
}

fn all_rows() -> Vec<ca::Row> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut out = Vec::new();
    let mut after = 0;
    loop {
        let page = ca::page(&conn, &Filter { after_seq: after, limit: 500, ..Default::default() }).expect("page");
        if page.is_empty() {
            return out;
        }
        after = page.last().expect("row").seq;
        out.extend(page);
    }
}

/// T-GATE-1 (behaviour) and T-GATE-3: with the tiers off an agent asks as
/// before whatever the general switches say; with them on, general off
/// (server, then agent) refuses the agent's ask and secret with 403
/// `cards_general_off`, while a person's own ask still works. Bite:
/// "remove the general gate from /cli/thread/ask".
#[test]
fn t_gate_3_general_off_refuses_agent_asks_and_never_a_persons() {
    let _home_lock = crate::test_support::lock_home();
    let (handle, project_id) = room("tier3");
    k2_core::permission::gate::set_general_switch(false);
    let r = ask(&project_id, &handle);
    assert_eq!(r.status, "200 OK", "tiers off = before the tiers: {}", r.body);

    k2_core::permission::gate::set_tiers_switch(true);
    let r = ask(&project_id, &handle);
    assert_error_code(&r, "403 Forbidden", crate::general_cards::CODE_OFF);
    assert_eq!(json_body(&r)["error"]["tier"], "general");
    let s = post_json(
        "/cli/thread/secret",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "name": "TIER_TOKEN", "for": "api.example.com" }),
    );
    assert_error_code(&s, "403 Forbidden", crate::general_cards::CODE_OFF);
    // A person's own ask is never tier-gated.
    let person = post_json("/cli/thread/ask", &HashMap::new(), serde_json::json!({ "addr": handle, "prompt": "Lunch?", "options": "Yes;No" }));
    assert_eq!(person.status, "200 OK", "{}", person.body);

    // Server on, the agent's own switch off.
    k2_core::permission::gate::set_general_switch(true);
    assert_eq!(ask(&project_id, &handle).status, "200 OK");
    k2_core::workspace::settings::set_agents_can_ask_person(&project_id, false).expect("agent off");
    assert_error_code(&ask(&project_id, &handle), "403 Forbidden", crate::general_cards::CODE_OFF);
    // The admin switch pair does not gate general asks (bite: "let the
    // admin switch also gate general verbs"): both admin switches are off
    // here and general on asks.
    k2_core::workspace::settings::set_agents_can_ask_person(&project_id, true).expect("agent on");
    assert!(!k2_core::permission::gate::enabled_for(&project_id));
    assert_eq!(ask(&project_id, &handle).status, "200 OK");
}

/// T-GATE-4: turning an agent's general switch off closes its pending
/// general cards (voided, no `closedAs`), one `closed` row each, one turn.
#[test]
fn t_gate_4_general_off_closes_pending_general_cards() {
    let _home_lock = crate::test_support::lock_home();
    let (handle, project_id) = room("tier4");
    k2_core::permission::gate::set_tiers_switch(true);
    let a = json_body(&ask(&project_id, &handle))["id"].as_str().expect("id").to_string();
    let b = json_body(&ask(&project_id, &handle))["id"].as_str().expect("id").to_string();
    let conv = json_body(&ask(&project_id, &handle))["conversation_id"].as_str().expect("conv").to_string();
    let n = crate::general_cards::close_for_switch_off(Some(&project_id), "owner");
    assert_eq!(n, 3, "three pending general cards closed");
    for id in [&a, &b] {
        let c = overlay::get_thread_doc(&conv, id).expect("doc").expect("card").choice.expect("choice");
        assert_eq!((c.status.as_str(), c.closed_as.as_deref()), ("voided", None), "{id}");
        let rows = rows_for(id);
        assert_eq!(rows.len(), 1, "{id}: one row");
        assert_eq!((rows[0].data.event.as_str(), rows[0].data.approver_kind.as_str()), ("closed", "k2"));
    }
    let turns = crate::permission::inject::sent_to(&handle);
    assert_eq!(turns.iter().filter(|t| t.as_str() == crate::general_cards::CLOSED_TURN).count(), 1, "one turn: {turns:?}");
    assert_eq!(crate::general_cards::close_for_switch_off(Some(&project_id), "owner"), 0, "turning it back on reopens nothing; a second close finds none");
}

/// T-AUD-1 (choose), T-AUD-2, T-AUD-6, T-AUD-8: one row per answer, keyed
/// by the workspace id (never the handle); the shown hash, the echo
/// (1 with a match, 0 without, a mismatch is 409 `card_changed` and no
/// row); a custom answer stores nothing (no hash either).
#[test]
fn choice_answers_write_one_row_keyed_by_workspace_id_with_the_echo() {
    let _home_lock = crate::test_support::lock_home();
    let (handle, project_id) = room("tieraud");
    let posted = json_body(&ask(&project_id, &handle));
    let id = posted["id"].as_str().expect("id").to_string();
    let conv = posted["conversation_id"].as_str().expect("conv").to_string();
    let doc = overlay::get_thread_doc(&conv, &id).expect("doc").expect("card");
    let shown = crate::card_audit::shown_of_doc(&doc).expect("a card has a shown hash");
    assert_eq!(shown, crate::card_audit::shown_choice(doc.choice.as_ref().expect("choice")));

    // A mismatching echo: 409 with the current hash and card, no row.
    let bad = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "answer": "Ship", "shownSha256": "0".repeat(64) }));
    assert_error_code(&bad, "409 Conflict", "card_changed");
    let body = json_body(&bad);
    assert_eq!(body["error"]["shownSha256"], shown.as_str());
    assert_eq!(body["card"]["id"], id.as_str(), "the current card rides the 409: {body}");
    assert!(rows_for(&id).is_empty(), "a mismatch writes no row");

    let ok = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "answer": "Ship", "shownSha256": shown, "client": "phone" }));
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    let rows = rows_for(&id);
    assert_eq!(rows.len(), 1, "one row per answer");
    let r = &rows[0].data;
    assert_eq!((r.tier.as_str(), r.kind.as_str(), r.event.as_str(), r.decision.as_str()), ("general", "choose", "answered", "answered"));
    assert_eq!(r.asked_by_workspace_id.as_deref(), Some(project_id.as_str()), "the id, never the handle");
    assert_ne!(r.asked_by_workspace_id.as_deref(), Some(handle.as_str()));
    assert_eq!((r.approver_kind.as_str(), r.approver_id.as_str(), r.auth_method.as_str()), ("owner_token", "owner", "owner_token"));
    assert_eq!((r.surface.as_str(), r.surface_source.as_str()), ("phone", "claimed"));
    assert_eq!((r.answer_index, r.shown_confirmed), (Some(0), 1));
    assert_eq!(r.answer_sha256.as_deref(), Some(ca::sha256_hex(b"Ship").as_str()));
    assert_eq!(r.shown_sha256, shown);
    assert_eq!(r.card_origin.as_deref(), Some("agent"));

    // A custom answer, no echo: nothing of the text is stored.
    let posted = json_body(&ask(&project_id, &handle));
    let id2 = posted["id"].as_str().expect("id").to_string();
    let planted = "planted-custom-answer-7f3a";
    let ok = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id2, "answer": planted }));
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    let r = &rows_for(&id2)[0].data;
    assert_eq!((r.answer_index, r.answer_sha256.as_deref(), r.shown_confirmed), (None, None, 0));

    // T-AUD-2: rename the handle; the rows still carry the id, and the old
    // handle reused elsewhere matches nothing.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE projects SET handle = ?1 WHERE id = ?2", rusqlite::params![format!("{handle}-new"), project_id]).expect("rename");
    }
    let (_, other) = seed(&handle);
    let all = all_rows();
    assert!(all.iter().all(|r| r.data.asked_by_workspace_id.as_deref() != Some(other.as_str())), "nothing matches the reused handle's workspace");
    assert_eq!(all.iter().filter(|r| r.data.asked_by_workspace_id.as_deref() == Some(project_id.as_str())).count(), 2);
    // T-AUD-8: no column of any row holds the planted text or its hash.
    let planted_hash = ca::sha256_hex(planted.as_bytes());
    for row in &all {
        let text = serde_json::to_string(row).expect("json");
        assert!(!text.contains(planted) && !text.contains(&planted_hash), "planted text stored: {text}");
    }
}

/// T-AUD-1 (secret) and T-AUD-8: a person's secret answer writes one
/// `provided` row; the value appears in no column, hashed or not.
#[test]
fn a_secret_answer_writes_a_provided_row_and_never_the_value() {
    let _home_lock = crate::test_support::lock_home();
    let (handle, project_id) = room("tiersec");
    let posted = post_json(
        "/cli/thread/secret",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "name": "TIER_SECRET", "for": "api.example.com" }),
    );
    assert_eq!(posted.status, "200 OK", "{}", posted.body);
    let id = json_body(&posted)["id"].as_str().expect("id").to_string();
    let value = "planted-secret-value-9c1e";
    let r = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "secret": value }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let rows = rows_for(&id);
    assert_eq!(rows.len(), 1);
    let d = &rows[0].data;
    assert_eq!((d.tier.as_str(), d.kind.as_str(), d.decision.as_str(), d.outcome.as_str()), ("general", "secret", "provided", "applied"));
    assert_eq!(d.answer_sha256, None, "a secret is never hashed here");
    let text = serde_json::to_string(&rows[0]).expect("json");
    assert!(!text.contains(value) && !text.contains(&ca::sha256_hex(value.as_bytes())), "{text}");
}

/// Sample cards: an agent raises one in its own room; the answer writes a
/// `sample` row of that kind and nothing else; another workspace's room
/// and a person are refused.
#[test]
fn sample_cards_live_in_the_agents_own_room_and_only_write_the_record() {
    let _home_lock = crate::test_support::lock_home();
    let (handle, project_id) = room("tiersam");
    let (other, _) = room("tierother");
    let r = post_json(crate::card_sample::ROUTE, &passport_params(&project_id, &handle), serde_json::json!({ "kind": "consent" }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_body(&r);
    let id = v["id"].as_str().expect("id").to_string();
    let conv = v["conversation_id"].as_str().expect("conv").to_string();
    let c = overlay::get_thread_doc(&conv, &id).expect("doc").expect("card").choice.expect("choice");
    assert_eq!(c.origin.as_deref(), Some("sample"));
    assert_eq!(c.general, Some(serde_json::json!({ "kind": "consent", "sample": true })));
    assert!(c.prompt.starts_with("Sample card"), "{}", c.prompt);
    let a = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "answer": "I agree" }));
    assert_eq!(a.status, "200 OK", "{}", a.body);
    let rows = rows_for(&id);
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].data.event.as_str(), rows[0].data.kind.as_str(), rows[0].data.card_origin.as_deref()), ("sample", "consent", Some("sample")));

    let away = post_json(crate::card_sample::ROUTE, &passport_params(&project_id, &handle), serde_json::json!({ "kind": "accept", "addr": other }));
    assert_error_code(&away, "403 Forbidden", "card_sample_own_room_only");
    let person = post_json(crate::card_sample::ROUTE, &HashMap::new(), serde_json::json!({ "kind": "accept", "addr": handle }));
    assert_error_code(&person, "403 Forbidden", "card_sample_agent_only");
    let bad = post_json(crate::card_sample::ROUTE, &passport_params(&project_id, &handle), serde_json::json!({ "kind": "payment" }));
    assert_error_code(&bad, "400 Bad Request", "usage");
}
