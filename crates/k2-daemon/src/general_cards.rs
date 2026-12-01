//! The general tier's gate (prd-permission-card-tiers-v1 §3.3, §4; S3).
//!
//! General kinds in this build: `choose` (`k2 thread ask`) and `secret`
//! (`k2 thread secret`). Signatures stay as before the tiers (admin-gated
//! by `approve.request`, off by default) until personal agents exist for
//! Admin and App users.
//!
//! With `cardTiers` on, an agent session's general ask (an agent harness
//! or a shell tab's passport, TCP or the cell socket) refuses with 403
//! `cards_general_off` while the server's `generalCards` or the agent's
//! own "Can ask its person" is off. A person's own ask (owner token, a
//! login) is never tier-gated. The refusal is never turned into a card: the
//! off-switch is the owner's deliberate choice.
//!
//! Turning general off (server or agent) closes that agent's pending
//! general cards: `voided` with no `closedAs` (the daemon's own close), a
//! `closed` answer-record row each, and one turn to the agent. Turning it
//! back on reopens nothing.

use std::collections::{BTreeMap, HashMap};

use serde_json::json;

use crate::cli_response::CliResponse;

pub(crate) const CODE_OFF: &str = "cards_general_off";

/// The agent's one turn when its pending general cards close.
pub(crate) const CLOSED_TURN: &str = "Your person turned off cards for you; the open ones were closed.";

/// 403 `cards_general_off` (exit 3 in the CLI).
pub(crate) fn off_response() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": {
                "code": CODE_OFF,
                "tier": "general",
                "hint": concat!("Your owner turned off cards for this agent, so you can't ask your person this way. Write to them in the Thread instead (", k2_core::cli_name!(), " thread <addr> \"…\"). It can't be requested."),
            }
        })
        .to_string(),
    }
}

/// The asking session's workspace when the caller is a session passport
/// (an agent or a shell tab, TCP or cell); None for a person.
fn asker_workspace(params: &HashMap<String, String>) -> Option<String> {
    crate::caller_workspace::principal_from_params(params).map(|p| p.workspace_uuid)
}

/// The gate on `k2 thread ask` / `k2 thread secret` (S3): Some(refusal)
/// for a session passport whose general cards are off, with tiers on.
pub(crate) fn refuse_ask(params: &HashMap<String, String>) -> Option<CliResponse> {
    if !k2_core::permission::gate::tiers_on() {
        return None;
    }
    let ws = asker_workspace(params)?;
    (!k2_core::permission::gate::general_ask_allowed(&ws)).then(off_response)
}

/// Is this Thread doc a general card an agent asked (a plain choice card,
/// or a secret card) and still pending?
pub(crate) fn is_pending_general(doc: &k2_core::overlay::doc::OverlayDoc) -> bool {
    let by_agent = !doc.by_person();
    match (&doc.choice, &doc.secret) {
        (Some(c), _) => by_agent && (c.action.is_none() || crate::mail::send_card::is_ours(c)) && c.status == "pending",
        (None, Some(s)) => by_agent && s.status == "pending",
        _ => false,
    }
}

pub(crate) fn project_of(conversation_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT project_id FROM overlay_conversations WHERE conversation_id = ?1", [conversation_id], |r| r.get(0)).ok()
}

/// Close the pending general cards of `workspace_id` (or, `None`, of every
/// agent: the server switch). Returns how many closed.
pub(crate) fn close_for_switch_off(workspace_id: Option<&str>, by: &str) -> usize {
    let now = k2_core::overlay::now_secs();
    let waiting = match k2_core::overlay::waiting_cards(None, now) {
        Ok(w) => w,
        Err(e) => {
            k2_core::log_debug!("ERROR [cards] general switch off: list waiting cards: {e}");
            return 0;
        }
    };
    let mut closed_by_ws: BTreeMap<String, usize> = BTreeMap::new();
    for (conv, card) in waiting {
        let Some(project) = project_of(&conv) else { continue };
        if workspace_id.is_some_and(|w| w != project) {
            continue;
        }
        let Ok(Some(doc)) = k2_core::overlay::get_thread_doc(&conv, &card) else { continue };
        if !is_pending_general(&doc) {
            continue;
        }
        let secret = doc.secret.is_some();
        if secret {
            if let Ok(v) = crate::vault::get() {
                let _ = v.request_void(&card, &k2_vault::Actor::System("cards".into()));
            }
        }
        match k2_core::overlay::close_card_as(&conv, &project, &card, None, None, None) {
            Ok(cb) => {
                crate::overlay_routes::publish_card_frame(&cb);
                // The email card keeps only its header (the message stays in
                // Settings → Approvals, undecided).
                if let Some(action) = doc.choice.as_ref().and_then(|c| c.action.as_ref()) {
                    crate::action_cards::after_close(action, &conv, &card);
                }
                let kind = crate::card_view::tier_kind(&doc).map(|(_, k)| k).unwrap_or_else(|| if secret { "secret".into() } else { "choose".into() });
                let kind = kind.as_str();
                let shown = crate::card_audit::shown_of_doc(&doc).unwrap_or_default();
                let mut row = crate::card_audit::base(k2_core::card_answers::event::CLOSED, "general", kind, &crate::card_audit::Approver::k2(), None);
                crate::card_audit::asked_by_doc(&mut row, &doc, &project);
                row.card_id = Some(card.clone());
                row.conversation_id = Some(conv.clone());
                row.decision = "closed".into();
                row.shown_sha256 = shown;
                row.revoke_via = None;
                row.scope_ref = Some(card.clone());
                crate::card_audit::write(&row);
                *closed_by_ws.entry(project).or_default() += 1;
            }
            Err(e) => k2_core::log_debug!("[cards] close {card}: {e}"),
        }
    }
    let mut total = 0;
    for (ws, n) in closed_by_ws {
        total += n;
        let addr = crate::permission::present::workspace_handle(&ws);
        crate::permission::inject::deliver(&addr, CLOSED_TURN);
    }
    if total > 0 {
        k2_core::log_debug!("[cards] general cards off ({by}): closed {total} pending card(s)");
    }
    total
}

// Tests: `overlay_routes/tests/card_tiers_tests.rs` (the routes end to end).
