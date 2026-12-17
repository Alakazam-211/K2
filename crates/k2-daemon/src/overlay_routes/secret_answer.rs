//! A secret card's answer, moved out of overlay_routes.rs as is (the
//! line ratchet); it reads the parent module's helpers.

use super::*;

/// A secret card answer: value → vault; the card turns `set` with the
/// reference; the agent's inject line names the reference, never a value.
pub(super) fn answer_secret_card(params: &HashMap<String, String>, resolved: &ResolvedOverlay, card_id: &str, session_author: &str) -> CliResponse {
    let actor = match card_answerer(params, resolved, session_author) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let vault = match crate::vault::get() {
        Ok(v) => v,
        Err(e) => return vault_error(&e),
    };
    let req = match vault.request_get(card_id) {
        Ok(r) => r,
        Err(e) => return vault_error(&e),
    };
    // The card answer record: the shown hash and the client's echo.
    let before = overlay::get_thread_doc(&resolved.conversation_id, card_id).ok().flatten();
    // A secret card for one person is answered by them only, checked before
    // the echo (the Steward's R6: the echo's 409 carries the card).
    if let Some(cf) = before.as_ref().and_then(|d| d.secret.as_ref()).and_then(|s| s.card_for.as_ref()) {
        let skin = request_skin();
        let viewer = crate::permission::view::viewer_of_login(if crate::session_author::is_owner_token(session_author) { "owner" } else { session_author });
        let looker = match skin.as_ref() {
            Some(p) => crate::card_view::Looker::Guest { pass: p, room: &resolved.project_id },
            None => crate::card_view::Looker::Person(&viewer),
        };
        if !crate::card_for::matches(cf, looker) {
            return crate::card_for::not_for_you();
        }
    }
    let shown = before.as_ref().and_then(crate::card_audit::shown_of_doc).unwrap_or_default();
    let shown_confirmed = match crate::card_audit::check_echo(params, &shown, before.as_ref()) {
        Ok(c) => c,
        Err(r) => return r,
    };
    // The Thread moved with its cards (a provider picked its own id) when the
    // card is in this Thread under another key: it is this chat's card.
    let in_this_thread = req.conversation == resolved.conversation_id || overlay::card_is_secret(&resolved.conversation_id, card_id).unwrap_or(false);
    if req.workspace_id != resolved.project_id || !in_this_thread {
        return forbidden("that card belongs to another chat");
    }
    let Some(value) = opt_param(params, "secret").or_else(|| opt_param(params, "value")) else {
        return usage("secret value required");
    };
    let hosts = match opt_param(params, "hosts") {
        None => None,
        Some(h) if h.trim_start().starts_with('[') => match serde_json::from_str::<Vec<String>>(&h) {
            Ok(v) => Some(v),
            Err(_) => return usage("hosts must be a list"),
        },
        Some(h) => Some(h.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()),
    };
    let delivery = match opt_param(params, "delivery").map(|d| crate::vault_routes::request_delivery(&d)) {
        Some(Ok(d)) => Some(d),
        Some(Err(e)) => return vault_error(&e),
        None => None,
    };
    // How the card showed it is sent, echoed on Save (prd-secret-card-
    // injection-v1 §2). A card that names one refuses an answer without it.
    let inject = match card_inject_param(params) {
        Ok(i) => i,
        Err(e) => return vault_error(&e),
    };
    // The chat as it answers now: a card followed from before a re-pin is
    // still received by the session running today.
    let chat_now = resolve_thread_addr(&resolved.requested_addr).unwrap_or_else(|_| resolved.clone());
    let receiver = card_receiver(&req, &chat_now);
    let ans = k2_vault::vault::CardAnswer {
        session_id: receiver.clone(),
        scope: opt_param(params, "scope"),
        hosts,
        delivery,
        confirmed_warnings: opt_param(params, "confirm").is_some_and(|c| c == "1" || c == "true"),
        // 0.46.3: the simple card drew "Sales will get this as a file it
        // can read" before Save; that is the readable-delivery disclosure.
        readable_disclosed: opt_param(params, "disclosed").is_some_and(|c| c == "1" || c == "true"),
        inject,
    };
    let guest = matches!(actor, k2_vault::Actor::Guest { .. });
    let scope_word = ans.scope.clone().unwrap_or_else(|| if guest { "session".into() } else { req.proposed_scope.clone() });
    let delivery_word = ans.delivery.unwrap_or(req.proposed_delivery);
    // A guest's non-fetch answer gets the vault's own refusal: no wake for it.
    if req.status == "pending" && scope_word == "session" && !(guest && delivery_word != k2_vault::Delivery::Fetch) {
        if let Some(r) = session_card_refused_to_save(receiver.as_deref(), delivery_word, guest, req.once) {
            if receiver.is_none() {
                wake_for_card(params, &chat_now, card_id, &req.name, session_author);
            }
            return r;
        }
    }
    let result = match vault.request_answer(card_id, k2_vault::SecretBytes::from_string(value), &ans, &actor) {
        Ok(r) => r,
        Err(e) => {
            // The vault found the request past its 7 days: the card says so.
            if e.code == "card_not_pending" && vault.request_get(card_id).is_ok_and(|r| r.status == "expired") {
                close_expired_card(&resolved.conversation_id, card_id);
            }
            return vault_error(&e);
        }
    };
    let m = &result.meta;
    // GH#81: which session a session card's secret is kept for, next to the
    // one that asked (they differ when the asker had ended). Ids only.
    if m.scope.kind == k2_vault::ScopeKind::Session {
        k2_core::log_debug!(
            "[vault] card {card_id} ({}) saved for session {} (asked by {}, delivery {}, expires {})",
            m.name,
            m.scope.id,
            req.session_id.as_deref().unwrap_or("-"),
            m.default_delivery,
            m.expires_at.as_deref().unwrap_or("-")
        );
    }
    let reference = crate::vault::display_ref(m).unwrap_or_else(|| result.reference.clone());
    let sites: Vec<String> = m
        .hosts
        .iter()
        .map(|h| h.split("://").nth(1).and_then(|x| x.rsplit_once(':')).map(|x| x.0.to_string()).unwrap_or_else(|| h.clone()))
        .collect();
    // SC-A17: how K2 sends it, in words, when K2 makes the call and the
    // card named it (or the person chose it). A card that named none keeps
    // today's line, byte for byte.
    let card_named_sending = req.inject.is_some() || ans.inject.is_some();
    let sends = match (card_named_sending, &m.inject, m.default_delivery) {
        (true, Some(i), k2_vault::Delivery::Fetch) => format!(", sent {}", i.words()),
        _ => String::new(),
    };
    // SC-A1: the card replaced a secret of that name, terms and all.
    let replaced = match (result.replaced, &result.inject_was) {
        (false, _) => String::new(),
        (true, Some(was)) => format!(" It replaced the earlier {} (that one was sent {was}).", m.name),
        (true, None) => format!(" It replaced the earlier {}.", m.name),
    };
    // A one-time secret is never put in the folder (§3.5): no delivery to report.
    let file_delivery = if req.once { None } else { card_file_delivery(&vault, receiver.as_deref(), &req.workspace_id, m) };
    let session_only = if m.scope.kind == k2_vault::ScopeKind::Session {
        concat!(" It stays with this chat until it expires: after a restart or --resume, the chat's next session gets it within a minute, or at once with ", cli_name!(), " vault sync. To keep it for good, ask again: ", cli_name!(), " thread secret --scope workspace.")
    } else {
        ""
    };
    let same_name = if m.scope.kind == k2_vault::ScopeKind::Session
        && !crate::vault_use_routes::session_secret_may_shadow(m)
        && vault.user_secret_exists(&k2_vault::Scope::workspace(req.workspace_id.clone()), &m.name)
    {
        format!(" A workspace secret named {0} also exists, and {CLI_NAME} vault fetch, file and env-file keep using it. To use the one just saved, pass --scope session. First check who gave it: {CLI_NAME} vault show {0} --scope session.", m.name)
    } else {
        String::new()
    };
    let shares = match result.shares_removed {
        0 => String::new(),
        1 => concat!(" ", product_name!(), " removed 1 share that could read more than this card says.").to_string(),
        n => format!(" {PRODUCT_NAME} removed {n} shares that could read more than this card says."),
    };
    // A server secret reaches only the workspaces it is shared with: Save
    // shared it with the one that asked (field report 0.46.10).
    let server_share = match &result.shared_with {
        Some(ws) => {
            let label = crate::vault::workspace_label(ws);
            let now = if m.default_delivery == k2_vault::Delivery::Env {
                format!(" In a running session: {CLI_NAME} vault env-file --secret {} --scope server.", m.name)
            } else {
                String::new()
            };
            format!(
                " Shared with ws:{label} as {}; other workspaces get it only when a person shares it ({CLI_NAME} vault grant {} --to ws:<name> --scope server).{now}",
                m.default_delivery, m.name
            )
        }
        None => String::new(),
    };
    let told = format!("{}{}{}{}{}", file_delivery.as_ref().map_or("", |(_, words)| words.as_str()), session_only, same_name, shares, server_share);
    // Everyone on the Thread reads the card: a session's id stays off it.
    let card_reference = (m.scope.kind != k2_vault::ScopeKind::Session).then(|| reference.clone());
    let mut cb = match overlay::mark_secret(&resolved.conversation_id, card_id, "set", card_reference, String::new(), card_actor_author(params, session_author)) {
        Ok(cb) => cb,
        Err(e @ overlay::CardError::Refused(_)) => return error_json("409 Conflict", "card_not_pending", e),
        // The vault has the value; only the card on the Thread is behind.
        Err(overlay::CardError::Store(e)) => {
            k2_core::log_debug!("[overlay] secret card {card_id}: saved in the vault, not marked set: {e}");
            let hint = format!(
                "{} is saved in the vault, but its card couldn't be marked as set: the server can't save Thread messages right now. Don't send it again.",
                m.name
            );
            return error_json("500 Internal Server Error", "store", hint);
        }
    };
    cb.inject_line = format!(
        "secret {} set on {} → {} ({}{}{}). Use: {}{}{}{}",
        m.name, overlay::card_echo::card_number(cb.seq),
        reference,
        m.default_delivery,
        sends,
        if sites.is_empty() { String::new() } else { format!("; {}", sites.join(", ")) },
        // The outcome is known: never "within a minute" beside it.
        if req.once {
            format!("{CLI_NAME} vault file {} (once; then it is deleted)", m.name)
        } else if file_delivery.is_some() {
            format!("{CLI_NAME} vault file --secret {} for a 0600 copy", m.name)
        } else {
            crate::vault_routes::use_hint(m)
        },
        if replaced.is_empty() && !told.is_empty() { "." } else { "" },
        replaced,
        told,
    );
    // One answer-record row: the secret was provided (never its value or
    // a hash of it), kept at the vault's scope.
    {
        let skin = request_skin();
        let approver = crate::card_audit::Approver::from_author(session_author, skin.as_ref());
        let mut row = crate::card_audit::base(k2_core::card_answers::event::ANSWERED, "general", "secret", &approver, Some(params));
        match before.as_ref() {
            Some(doc) => crate::card_audit::asked_by_doc(&mut row, doc, &resolved.project_id),
            None => crate::card_audit::asked_by_agent(&mut row, &resolved.project_id),
        }
        row.asked_by_session_id = req.session_id.clone();
        if let Some(cf) = before.as_ref().and_then(|d| d.secret.as_ref()).and_then(|s| s.card_for.as_ref()) {
            let (k, id) = crate::card_for::asked_for(cf);
            row.asked_for_kind = Some(k.into());
            row.asked_for_id = Some(id);
        }
        row.card_id = Some(card_id.to_string());
        row.request_id = Some(card_id.to_string());
        row.conversation_id = Some(resolved.conversation_id.clone());
        row.decision = "provided".into();
        row.shown_sha256 = shown.clone();
        row.shown_confirmed = shown_confirmed;
        row.scope_kind = match m.scope.kind {
            k2_vault::ScopeKind::Session => "session",
            k2_vault::ScopeKind::Workspace => "workspace",
            _ => "server",
        }
        .into();
        row.scope_ref = Some(m.id.clone());
        row.expires_at = m.expires_at.as_deref().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map(|t| t.timestamp());
        row.grant = if row.expires_at.is_some() { "time_boxed" } else { "until_revoked" }.into();
        row.outcome = "applied".into();
        crate::card_audit::write(&row);
    }
    let from = card_actor_from(params, resolved, session_author);
    note_card_reader(params, session_author, &cb);
    fire_card_callbacks(resolved, &from, vec![cb.clone()], true);
    let mut answer = serde_json::json!({
        "ok": true,
        "id": cb.doc_id,
        "seq": cb.seq,
        "kind": cb.doc.kind,
        "status": "set",
        "name": m.name,
        "ref": reference,
        "trimmed": result.trimmed,
        "replaced": result.replaced,
        "agentCanSee": m.agent_can_see(),
        "sharesRemoved": result.shares_removed,
        "conversation_id": resolved.conversation_id,
        "addr": resolved.addr,
    });
    if let Some((delivered, _)) = &file_delivery {
        answer["fileDelivered"] = serde_json::json!(delivered);
    }
    if guest {
        if let Some(o) = answer.as_object_mut() {
            o.remove("ref");
        }
    }
    CliResponse::ok_json(answer.to_string())
}
