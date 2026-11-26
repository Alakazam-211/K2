//! Sample cards for App QA (`k2 thread card-sample <kind>`,
//! `POST /cli/thread/card-sample {kind, addr?}`): an agent raises a sample
//! of a general kind that has no real card yet (`accept`, and the reserved
//! `send_confirm`, `connect`, `share`, `consent`, prd-permission-card-tiers-v1
//! §2.5) in its OWN room only, so an App can draw and answer every kind
//! with no real effect.
//!
//! A sample is a plain choice card (its prompt says it is a sample and
//! carries the whole question, so any client draws it) with
//! `choice.origin = "sample"` and `choice.general = {kind, sample: true}`.
//! Its answer does nothing but write the answer record's row, with event
//! `sample` and `kind` the sample's kind. Agent sessions only; refused
//! outside the agent's own workspace's Thread and rooms.

use std::collections::HashMap;

use serde_json::json;

use crate::cli_response::CliResponse;

pub(crate) const ROUTE: &str = "/cli/thread/card-sample";

/// `(kind, prompt, options)`: the §2.5 shapes, each prompt complete.
pub(crate) const KINDS: &[(&str, &str, &[&str])] = &[
    ("accept", "Sample card (nothing happens when you answer): accept something sent to you?", &["Accept", "Decline"]),
    ("send_confirm", "Sample card (nothing happens when you answer): send this message, exactly, to the recipient shown?", &["Send", "Don't send"]),
    ("connect", "Sample card (nothing happens when you answer): link one of your own accounts for this agent's use?", &["Connect…", "Not now"]),
    ("share", "Sample card (nothing happens when you answer): pick something of your own to hand this agent?", &["Choose…", "Not now"]),
    ("consent", "Sample card (nothing happens when you answer): do you agree to the text shown?", &["I agree", "I don't agree"]),
];

fn refuse(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse { status, content_type: "application/json", body: json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string() }
}

/// The sample's kind on a card (None for every other card).
pub(crate) fn kind_of(choice: &k2_core::overlay::doc::ChoiceBody) -> Option<String> {
    if choice.origin.as_deref() != Some("sample") {
        return None;
    }
    choice.general.as_ref()?.get("kind")?.as_str().map(str::to_string)
}

pub(crate) fn handle(params: &HashMap<String, String>) -> CliResponse {
    // Only with the card tiers on (F10): off, an unknown path, as before.
    if !k2_core::permission::gate::tiers_on() {
        return CliResponse::not_found();
    }
    let Some(principal) = crate::caller_workspace::principal_from_params(params) else {
        return refuse("403 Forbidden", "card_sample_agent_only", "an agent raises a sample card in its own room; a person answers it");
    };
    let kind = params.get("kind").map(|k| k.trim().to_string()).unwrap_or_default();
    let Some((kind, prompt, options)) = KINDS.iter().find(|(k, ..)| *k == kind) else {
        let names: Vec<&str> = KINDS.iter().map(|(k, ..)| *k).collect();
        return refuse("400 Bad Request", "usage", &format!("kind is one of: {}", names.join(", ")));
    };
    if let Some(r) = crate::general_cards::refuse_ask(params) {
        return r;
    }
    let addr = params.get("addr").map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).unwrap_or_else(|| principal.agent_address.clone());
    let resolved = match crate::overlay_routes::resolve_card_room(&addr) {
        Ok(r) => r,
        Err(e) => return e,
    };
    if resolved.0 != principal.workspace_uuid {
        return refuse("403 Forbidden", "card_sample_own_room_only", "a sample card goes only in your own Thread or one of your own rooms");
    }
    let (conversation_id, to) = (resolved.1, resolved.2);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let posted = k2_core::overlay::post_choice_tagged(
        &conn,
        &conversation_id,
        &principal.workspace_uuid,
        &principal.agent_address,
        &to,
        prompt,
        options.iter().map(|o| o.to_string()).collect(),
        Some(k2_core::overlay::now_secs() + 7 * 86_400),
        Some(k2_core::overlay::PostAuthor::agent(&principal.agent_address)),
        Some("sample".to_string()),
        Some(json!({ "kind": kind, "sample": true })),
    );
    match posted {
        Ok((item, links)) => {
            crate::overlay_ws::emit_links(&links, &item.doc);
            drop(conn);
            CliResponse::ok_json(
                json!({ "ok": true, "id": item.id, "seq": item.seq, "kind": "choice", "sample": true, "cardKind": kind, "conversation_id": conversation_id, "addr": to })
                    .to_string(),
            )
        }
        Err(e) => refuse("400 Bad Request", "usage", &e),
    }
}
