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
    // Off, the route is unknown.
    let (handle0, project0) = room("tiersamoff");
    let off = post_json(crate::card_sample::ROUTE, &passport_params(&project0, &handle0), serde_json::json!({ "kind": "consent" }));
    assert_eq!(off.status, "404 Not Found", "{}", off.body);
    k2_core::permission::gate::set_tiers_switch(true);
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

fn guest_pass(project_id: &str, principal: &str) -> SkinPass {
    SkinPass {
        id: format!("t-{}", uuid::Uuid::new_v4()),
        principal_id: Some(principal.to_string()),
        username: "dana-guest".into(),
        caps: vec![k2_core::skin::CAP_THREAD_READ.into(), k2_core::skin::CAP_THREAD_POST.into()],
        rooms: vec![project_id.to_string()],
        session: true,
        room_policy: [(project_id.to_string(), vec![k2_core::skin::CAP_THREAD_READ.to_string(), k2_core::skin::CAP_THREAD_POST.to_string()])]
            .into_iter()
            .collect(),
        app: "shop".into(),
        room_paths: Default::default(),
        expires_at: None,
        chat: false,
    }
}

fn settings_card(project_id: &str, conv: &str) -> String {
    let action = overlay::CardAction {
        id: "folder.trust".into(),
        params: serde_json::json!({ "path": "/srv/hidden-folder-name" }),
        dedupe: format!("d-{}", uuid::Uuid::new_v4()),
        result: None,
        view: None,
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    let (item, _) = overlay::post_choice_with_action(&conn, conv, project_id, "k2", "k2", "Trust the folder hidden-folder-name?", vec!["Trust".into(), "Not now".into()], false, None, Some(action))
        .expect("post a K2 settings card");
    item.id
}

/// T-APP-1, T-APP-2, T-APP-3, T-APP-5: a guest with `cards=3` sees a
/// general card it may answer and answers it (an `app_user` row, no name);
/// an admin card in the same room reaches it as the stub (no prompt, names
/// or options), and without `cards=3` is dropped as before; answering the
/// admin card's id is 403 `action_card_person_only` with `required:
/// "admin"`; `cards.pending` lists only this guest's waiting general cards.
#[test]
fn app_users_answer_general_cards_and_see_admin_cards_as_a_stub() {
    let _home_lock = crate::test_support::lock_home();
    let handle = format!("tierapp{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let pass = guest_pass(&project_id, "p-guest-1");
    let general = json_body(&ask(&project_id, &handle))["id"].as_str().expect("id").to_string();
    let admin = settings_card(&project_id, &conv);

    let page = |cards: &str| {
        let mut p = params_of(&[("addr", handle.as_str())]);
        if !cards.is_empty() {
            p.insert("cards".into(), cards.into());
        }
        with_request_skin(Some(pass.clone()), || json_body(&dispatch("/cli/thread", &p).expect("GET thread")))
    };
    let v3 = page("3");
    let items = v3["items"].as_array().expect("items");
    let g = items.iter().find(|i| i["id"] == general.as_str()).expect("the general card");
    assert_eq!((g["doc"]["cardTier"].as_str(), g["doc"]["cardKind"].as_str(), g["doc"]["canAnswer"].as_bool()), (Some("general"), Some("choose"), Some(true)), "{g}");
    let a = items.iter().find(|i| i["id"] == admin.as_str()).expect("the admin card's place");
    let stub = a["doc"].to_string();
    assert_eq!(a["doc"]["kind"], crate::card_view::STUB_KIND, "{stub}");
    for leak in ["hidden-folder-name", "Trust", "folder.trust", handle.as_str()] {
        assert!(!stub.contains(leak), "the stub leaks {leak}: {stub}");
    }
    let old = page("");
    assert!(old["items"].as_array().expect("items").iter().all(|i| i["id"] != admin.as_str()), "without cards=3 the admin card is dropped as before");

    // cards.pending: this guest's waiting general card, never the admin one.
    let pending = crate::cards_routes::pending(&crate::caller_who::Who::Wrong, Some(&pass));
    let pv = json_body(&pending);
    let ids: Vec<&str> = pv["cards"].as_array().expect("cards").iter().filter_map(|c| c["id"].as_str()).collect();
    assert!(ids.contains(&general.as_str()) && !ids.contains(&admin.as_str()), "{pv}");

    // The admin card's id: refused, saying who answers it.
    let r = with_request_skin(Some(pass.clone()), || post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": admin, "answer": "Trust" })));
    assert_error_code(&r, "403 Forbidden", "action_card_person_only");
    assert_eq!(json_body(&r)["error"]["required"], "admin");

    // The general card: answered by the App user, one row, no name.
    let shown = g["doc"]["shownSha256"].as_str().expect("shown").to_string();
    let r = with_request_skin(Some(pass.clone()), || {
        post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": general, "answer": "Ship", "shownSha256": shown, "client": "app" }))
    });
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let rows = rows_for(&general);
    assert_eq!(rows.len(), 1);
    let d = &rows[0].data;
    assert_eq!((d.approver_kind.as_str(), d.approver_id.as_str(), d.approver_name.as_deref()), ("app_user", "app:shop:p-guest-1", None));
    assert_eq!((d.auth_method.as_str(), d.surface.as_str(), d.surface_source.as_str(), d.place.as_str(), d.shown_confirmed), ("app_session", "app", "observed", "app", 1));
}

/// T-AUD-7 (direct form, K5's addition): a person's direct switch ON
/// writes `set_directly` (until revoked); OFF writes `revoked` naming that
/// row; the original row is never touched (byte-compare). A card's own
/// apply writes no direct row.
#[test]
fn direct_switch_changes_write_set_directly_then_revoked() {
    let _home_lock = crate::test_support::lock_home();
    let (_handle, project_id) = room("tiersw");
    let set = |on: bool, ingress: &str| {
        crate::sidecar_routes::handle(
            "/cli/agent-access/set",
            crate::sidecar_routes::Caller::Owner,
            serde_json::json!({ "workspace": project_id, "toggle": "chat_refresh", "value": on }).to_string().as_bytes(),
            &HashMap::new(),
            ingress,
        )
    };
    let mine = |all: Vec<ca::Row>| -> Vec<ca::Row> { all.into_iter().filter(|r| r.data.target_workspace_id.as_deref() == Some(project_id.as_str())).collect() };
    let r = set(true, "loopback");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let rows = mine(all_rows());
    assert_eq!(rows.len(), 1, "one set_directly row");
    let on_row = rows[0].clone();
    assert_eq!((on_row.data.event.as_str(), on_row.data.grant.as_str(), on_row.data.action.as_deref()), ("set_directly", "until_revoked", Some("chat.refresh")));
    assert_eq!(on_row.data.approver_kind, "owner_token");
    let r = set(false, "loopback");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let rows = mine(all_rows());
    assert_eq!(rows.len(), 2);
    let off = &rows[1].data;
    assert_eq!((off.event.as_str(), off.revokes_row_id.as_deref(), off.revoke_via.as_deref()), ("revoked", Some(on_row.row_id.as_str()), Some("settings")));
    assert_eq!((off.revoked_at, off.revoked_by.as_deref()), (Some(off.at), Some("owner")));
    assert_eq!(serde_json::to_string(&rows[0]).expect("json"), serde_json::to_string(&on_row).expect("json"), "the original row is untouched");
    let n = all_rows().len();
    let r = set(true, "permission-card");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(all_rows().len(), n, "a card's own apply is recorded by the card's row");
}

/// T-APP-4 and §5 (`--for`): a card for one App user is not another's
/// (`canAnswer:false`, `not_for_you`, 403 `card_not_for_you`, no row); a
/// room card is any App user's in the room; a login the agent may not ask
/// is refused at the ask.
#[test]
fn a_card_for_one_person_is_answered_by_them_only() {
    let _home_lock = crate::test_support::lock_home();
    // `--for` is a tier feature, and a preview behind the owner's switch.
    k2_core::permission::gate::set_tiers_switch(true);
    k2_core::permission::gate::set_card_for_switch(true);
    let handle = format!("tierfor{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let me = guest_pass(&project_id, "p-guest-1");
    let ask_for = |f: &str| {
        post_json(
            "/cli/thread/ask",
            &passport_params(&project_id, &handle),
            serde_json::json!({ "addr": handle, "prompt": "Ready?", "options": "Yes;No", "for": f }),
        )
    };
    let other = json_body(&ask_for("app:shop:p-guest-2"))["id"].as_str().expect("id").to_string();
    let room = json_body(&ask_for("room"))["id"].as_str().expect("id").to_string();
    let doc = overlay::get_thread_doc(&conv, &other).expect("doc").expect("card");
    assert_eq!(doc.choice.as_ref().and_then(|c| c.card_for.clone()).map(|f| (f.kind, f.id)), Some(("app_user".to_string(), "app:shop:p-guest-2".to_string())));

    let mut p = params_of(&[("addr", handle.as_str())]);
    p.insert("cards".into(), "3".into());
    let page = with_request_skin(Some(me.clone()), || json_body(&dispatch("/cli/thread", &p).expect("GET thread")));
    let item = |id: &str| page["items"].as_array().expect("items").iter().find(|i| i["id"] == id).expect("item").clone();
    let o = item(&other);
    assert_eq!((o["doc"]["canAnswer"].as_bool(), o["doc"]["canAnswerWhy"].as_str()), (Some(false), Some("not_for_you")), "{o}");
    assert_eq!(o["doc"]["cardFor"]["kind"], "app_user");
    let r = item(&room);
    assert_eq!((r["doc"]["canAnswer"].as_bool(), r["doc"]["cardFor"]["kind"].as_str()), (Some(true), Some("room")), "{r}");

    let refused = with_request_skin(Some(me.clone()), || post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": other, "answer": "Yes" })));
    assert_error_code(&refused, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    // R6: with a stale echo too, never the echo's 409 with the card in it
    // (bite: check the echo before the card's `for`).
    let stale = with_request_skin(Some(me.clone()), || {
        post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": other, "answer": "Yes", "shownSha256": "0".repeat(64) }))
    });
    assert_error_code(&stale, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    assert!(json_body(&stale).get("card").is_none(), "the card never goes back to someone it isn't for: {}", stale.body);
    assert!(rows_for(&other).is_empty(), "a refused answer writes no row");
    let ok = with_request_skin(Some(me.clone()), || post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": room, "answer": "Yes" })));
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    let d = rows_for(&room)[0].data.clone();
    assert_eq!((d.asked_for_kind.as_deref(), d.asked_for_id.as_deref()), (Some("room"), Some(project_id.as_str())));

    // R2 (the Steward): dismissing a card for one person. Another App user
    // and a Member are refused (bite: drop `dismiss_reason` from the void
    // route); the person it is for dismisses it as any card; the owner
    // closes it as housekeeping, and the close says so.
    let mine = json_body(&ask_for("app:shop:p-guest-1"))["id"].as_str().expect("id").to_string();
    let void = |id: &str| serde_json::json!({ "addr": handle, "id": id }).to_string();
    let status_of = |id: &str| overlay::get_thread_doc(&conv, id).expect("doc").expect("card").choice.expect("choice").status;
    let r = with_request_skin(Some(me.clone()), || dispatch_post("/cli/thread/void", &HashMap::new(), void(&other).as_bytes()));
    assert_error_code(&r, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    k2_core::connect_users::add_user("tierfor-dm-member", "correct-horse-battery-staple-1").expect("add");
    let r = dispatch_post_as("/cli/thread/void", &HashMap::new(), void(&other).as_bytes(), "tierfor-dm-member");
    assert_error_code(&r, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    assert_eq!(status_of(&other), "pending", "a refused dismiss leaves it waiting");
    let r = with_request_skin(Some(me.clone()), || dispatch_post("/cli/thread/void", &HashMap::new(), void(&mine).as_bytes()));
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert_eq!(json_body(&r)["reason"], serde_json::Value::Null, "{}", r.body);
    let r = dispatch_post_as("/cli/thread/void", &HashMap::new(), void(&other).as_bytes(), "owner");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v = json_body(&r);
    assert_eq!((v["closedAs"].as_str(), v["reason"].as_str()), (Some("dismissed"), Some(crate::card_for::HOUSEKEEPING)), "{v}");

    // A Member login that never allowed this agent: refused at the ask.
    k2_core::connect_users::add_user("tierfor-member", "correct-horse-battery-staple-1").expect("add");
    let r = ask_for("tierfor-member");
    assert_error_code(&r, "403 Forbidden", "card_for_not_allowed");
    let r = ask_for("nobody-by-that-name");
    assert_error_code(&r, "404 Not Found", "card_for_unknown");
}

/// With the tiers off, a card for one person is refused (409
/// `card_tiers_off`), never posted for everyone: `k2 thread ask --for` and
/// `k2 thread secret --person` alike, and nothing lands on the Thread.
/// Bites: drop either refusal and that ask is a 200.
#[test]
fn a_card_for_one_person_is_refused_with_the_tiers_off() {
    let _home_lock = crate::test_support::lock_home();
    crate::vault::ensure_test_vault();
    let handle = format!("tierforoff{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let items = || overlay::read_thread_page(&conv, None, None, 50).expect("page").items.len();
    let before = items();
    let r = post_json(
        "/cli/thread/ask",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "prompt": "Ready?", "options": "Yes;No", "for": "app:shop:p-guest-2" }),
    );
    assert_error_code(&r, "409 Conflict", crate::card_for::CODE_TIERS_OFF);
    assert!(json_body(&r)["error"]["hint"].as_str().expect("hint").contains("per-person cards need card tiers"), "{}", r.body);
    let s = post_json(
        "/cli/thread/secret",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "name": "OFF_TOKEN", "for": "api.example.com", "card_for": "app:shop:p-guest-2" }),
    );
    assert_error_code(&s, "409 Conflict", crate::card_for::CODE_TIERS_OFF);
    assert_eq!(items(), before, "nothing posted");
    // Without them, both ask as before.
    let r = post_json("/cli/thread/ask", &passport_params(&project_id, &handle), serde_json::json!({ "addr": handle, "prompt": "Ready?", "options": "Yes;No" }));
    assert_eq!(r.status, "200 OK", "{}", r.body);
}

/// 0.46.20: with the tiers on (the default) but the owner's
/// `cardForPreview` off (the default), a card for one person is refused
/// (409 `card_for_off`), never posted for everyone; the preview on lets it
/// through. Bites: drop `card_for_on` from either refusal and that ask is
/// a 200.
#[test]
fn a_card_for_one_person_is_refused_while_the_preview_is_off() {
    let _home_lock = crate::test_support::lock_home();
    crate::vault::ensure_test_vault();
    k2_core::permission::gate::set_tiers_switch(true);
    let handle = format!("tierforpre{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let items = || overlay::read_thread_page(&conv, None, None, 50).expect("page").items.len();
    let before = items();
    let ask = || {
        post_json(
            "/cli/thread/ask",
            &passport_params(&project_id, &handle),
            serde_json::json!({ "addr": handle, "prompt": "Ready?", "options": "Yes;No", "for": "room" }),
        )
    };
    let r = ask();
    assert_error_code(&r, "409 Conflict", crate::card_for::CODE_PREVIEW_OFF);
    assert!(json_body(&r)["error"]["hint"].as_str().expect("hint").contains("preview"), "{}", r.body);
    let s = post_json(
        "/cli/thread/secret",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "name": "PRE_TOKEN", "for": "api.example.com", "card_for": "app:shop:p-guest-2" }),
    );
    assert_error_code(&s, "409 Conflict", crate::card_for::CODE_PREVIEW_OFF);
    assert_eq!(items(), before, "nothing posted");
    k2_core::permission::gate::set_card_for_switch(true);
    let r = ask();
    assert_eq!(r.status, "200 OK", "the preview on: {}", r.body);
}

/// A secret card for one LOGIN: the owner token, an Admin, another login
/// and an App guest are each refused (403 `card_not_for_you`) and save
/// nothing; that login answers. Bite: let any login match a person card.
#[test]
fn a_secret_card_for_one_login_is_theirs_only() {
    let _home_lock = crate::test_support::lock_home();
    crate::vault::ensure_test_vault();
    k2_core::permission::gate::set_tiers_switch(true);
    k2_core::permission::gate::set_card_for_switch(true);
    let handle = format!("tierseclog{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let login = |name: &str, role: k2_core::connect_users::Role| {
        k2_core::connect_users::add_user(name, "correct-horse-battery-staple-1").expect("add");
        if role != k2_core::connect_users::Role::Member {
            k2_core::connect_users::set_role(name, role).expect("role");
        }
        name.to_string()
    };
    let tag = &uuid::Uuid::new_v4().simple().to_string()[..6];
    let x = login(&format!("x{tag}"), k2_core::connect_users::Role::Member);
    let admin = login(&format!("adm{tag}"), k2_core::connect_users::Role::Admin);
    let other = login(&format!("oth{tag}"), k2_core::connect_users::Role::Member);
    // X allowed this agent to ask them.
    {
        let person = crate::approve::people::id_of_login(&x).or_else(|| k2_core::connect_users::user_uuid(&x).ok().flatten()).expect("x's id");
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::approve_requests::set_rule(&conn, &person, &project_id, Some(k2_core::approve_requests::Rule::Allow), k2_core::overlay::now_secs()).expect("allow");
    }
    let asker = uuid::Uuid::new_v4().to_string();
    crate::session_liveness::note_spawning(&asker);
    let mut params = passport_params(&project_id, &handle);
    params.insert("cell_session_id".into(), asker.clone());
    let posted = post_json(
        "/cli/thread/secret",
        &params,
        serde_json::json!({ "addr": handle, "name": "X_LOGIN_TOKEN", "for": "api.example.com", "card_for": x }),
    );
    assert_eq!(posted.status, "200 OK", "{}", posted.body);
    let id = json_body(&posted)["id"].as_str().expect("id").to_string();
    let doc = overlay::get_thread_doc(&conv, &id).expect("doc").expect("card");
    assert_eq!(doc.secret.as_ref().and_then(|s| s.card_for.clone()).map(|f| f.kind), Some("person".to_string()));

    let body = |v: &str| serde_json::json!({ "addr": handle, "id": id, "secret": v }).to_string();
    let still_pending = || {
        let d = overlay::get_thread_doc(&conv, &id).expect("doc").expect("card");
        assert_eq!(d.secret.as_ref().map(|s| s.status.as_str()), Some("pending"), "nothing saved");
        assert!(rows_for(&id).is_empty(), "no row");
    };
    let owner = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "secret": "by-owner" }));
    assert_error_code(&owner, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    still_pending();
    for who in [&admin, &other] {
        let r = dispatch_post_as("/cli/thread/answer", &HashMap::new(), body("by-someone-else").as_bytes(), who);
        assert_error_code(&r, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
        still_pending();
    }
    let guest = with_request_skin(Some(guest_pass(&project_id, "p-guest-z")), || {
        post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "secret": "by-guest" }))
    });
    assert_error_code(&guest, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    still_pending();
    let ok = dispatch_post_as("/cli/thread/answer", &HashMap::new(), body("x-login-value").as_bytes(), &x);
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    let rows = rows_for(&id);
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].data.asked_for_kind.as_deref(), rows[0].data.approver_kind.as_str()), (Some("login"), "login"));
}

/// A secret card for one App user is answerable
/// by that App user only, and `cards.pending` lists it only to them. Bites:
/// drop the answer check (the other App user's answer goes through), or
/// drop the secret's `for` from `card_for_of` (the other App user sees it
/// pending).
#[test]
fn a_secret_card_for_one_app_user_is_theirs_only() {
    let _home_lock = crate::test_support::lock_home();
    crate::vault::ensure_test_vault();
    k2_core::permission::gate::set_tiers_switch(true);
    k2_core::permission::gate::set_card_for_switch(true);
    let handle = format!("tiersecfor{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);
    let asker = uuid::Uuid::new_v4().to_string();
    crate::session_liveness::note_spawning(&asker);
    let mut params = passport_params(&project_id, &handle);
    params.insert("cell_session_id".into(), asker.clone());
    let posted = post_json(
        "/cli/thread/secret",
        &params,
        serde_json::json!({ "addr": handle, "name": "X_TOKEN", "for": "api.example.com", "card_for": "app:shop:p-guest-x" }),
    );
    assert_eq!(posted.status, "200 OK", "{}", posted.body);
    let id = json_body(&posted)["id"].as_str().expect("id").to_string();
    let doc = overlay::get_thread_doc(&conv, &id).expect("doc").expect("card");
    assert_eq!(
        doc.secret.as_ref().and_then(|s| s.card_for.clone()).map(|f| (f.kind, f.id)),
        Some(("app_user".to_string(), "app:shop:p-guest-x".to_string()))
    );

    let x = guest_pass(&project_id, "p-guest-x");
    let y = guest_pass(&project_id, "p-guest-y");
    let pending_ids = |p: &SkinPass| -> Vec<String> {
        let v = json_body(&crate::cards_routes::pending(&crate::caller_who::Who::Wrong, Some(p)));
        v["cards"].as_array().expect("cards").iter().filter_map(|c| c["id"].as_str().map(str::to_string)).collect()
    };
    assert!(pending_ids(&x).contains(&id), "listed to the App user it is for");
    assert!(!pending_ids(&y).contains(&id), "never listed to another App user");

    let answer = |p: &SkinPass, value: &str| {
        with_request_skin(Some(p.clone()), || post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "secret": value })))
    };
    let refused = answer(&y, "planted-by-y");
    assert_error_code(&refused, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    assert!(rows_for(&id).is_empty(), "a refused answer writes no row");
    // R6: a stale echo from someone it isn't for is not_for_you, never the
    // echo's 409 with the card in it (bite: check the echo first).
    let stale = with_request_skin(Some(y.clone()), || {
        post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": id, "secret": "planted-by-y", "shownSha256": "0".repeat(64) }))
    });
    assert_error_code(&stale, "403 Forbidden", crate::card_for::CODE_NOT_FOR_YOU);
    assert!(json_body(&stale).get("card").is_none(), "the card never goes back to someone it isn't for: {}", stale.body);
    let still = overlay::get_thread_doc(&conv, &id).expect("doc").expect("card");
    assert_eq!(still.secret.as_ref().map(|s| s.status.as_str()), Some("pending"), "and saves nothing");
    let ok = answer(&x, "x-value-123");
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    let rows = rows_for(&id);
    assert_eq!(rows.len(), 1);
    let d = &rows[0].data;
    assert_eq!(
        (d.asked_for_kind.as_deref(), d.asked_for_id.as_deref(), d.approver_id.as_str()),
        (Some("app_user"), Some("app:shop:p-guest-x"), "app:shop:p-guest-x")
    );
}

/// T-AUD-6 on the secret and the K2 settings-card paths: a
/// mismatching `shownSha256` decides nothing and writes no row;
/// a matching one writes `shown_confirmed: 1`. Bites: drop the echo check
/// on either path and the stale answer goes through.
#[test]
fn a_stale_echo_is_refused_on_the_secret_and_settings_card_paths() {
    let _home_lock = crate::test_support::lock_home();
    crate::vault::ensure_test_vault();
    let handle = format!("tierecho{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let conv = uuid::Uuid::new_v4().to_string();
    pin(&project_id, &conv);

    // The secret path.
    let posted = post_json(
        "/cli/thread/secret",
        &passport_params(&project_id, &handle),
        serde_json::json!({ "addr": handle, "name": "ECHO_TOKEN", "for": "api.example.com" }),
    );
    assert_eq!(posted.status, "200 OK", "{}", posted.body);
    let sid = json_body(&posted)["id"].as_str().expect("id").to_string();
    let stale = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": sid, "secret": "v-1", "shownSha256": "0".repeat(64) }));
    assert_error_code(&stale, "409 Conflict", "card_changed");
    assert!(rows_for(&sid).is_empty(), "a stale secret answer writes no row");
    let doc = overlay::get_thread_doc(&conv, &sid).expect("doc").expect("card");
    assert_eq!(doc.secret.as_ref().map(|s| s.status.as_str()), Some("pending"), "and saves nothing");
    let shown = crate::card_audit::shown_of_doc(&doc).expect("shown");
    let ok = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": sid, "secret": "v-1", "shownSha256": shown }));
    assert_eq!(ok.status, "200 OK", "{}", ok.body);
    assert_eq!(rows_for(&sid)[0].data.shown_confirmed, 1);

    // The K2 settings-card path.
    let kid = settings_card(&project_id, &conv);
    let stale = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": kid, "answer": "Not now", "shownSha256": "f".repeat(64) }));
    assert_error_code(&stale, "409 Conflict", "card_changed");
    assert!(rows_for(&kid).is_empty(), "a stale settings-card answer writes no row");
    let kdoc = overlay::get_thread_doc(&conv, &kid).expect("doc").expect("card");
    assert_eq!(kdoc.choice.as_ref().map(|c| c.status.as_str()), Some("pending"), "and runs nothing");
    // The matching echo gets past the check to the action itself (this
    // test card's options aren't folder.trust's real answers, so the action
    // refuses the answer: not `card_changed`).
    let kshown = crate::card_audit::shown_of_doc(&kdoc).expect("shown");
    let past = post_json("/cli/thread/answer", &HashMap::new(), serde_json::json!({ "addr": handle, "id": kid, "answer": "Not now", "shownSha256": kshown }));
    assert_error_code(&past, "409 Conflict", "action_failed");
}

/// A sample card the store can't take is the store's failure, not a wrong
/// call.
#[test]
fn a_sample_card_the_store_refuses_is_a_store_failure() {
    use k2_core::overlay::store::{self, DiskMode};
    let _home_lock = crate::test_support::lock_home();
    let disk = store::scoped_for_test();
    k2_core::permission::gate::set_tiers_switch(true);
    let (handle, project_id) = room("tiersamdisk");
    disk.disk(DiskMode::SyncFails);
    let r = post_json(crate::card_sample::ROUTE, &passport_params(&project_id, &handle), serde_json::json!({ "kind": "consent" }));
    disk.disk(DiskMode::Works);
    assert_error_code(&r, "500 Internal Server Error", "store");
    assert!(r.body.contains("Nothing was saved"), "{}", r.body);
}
