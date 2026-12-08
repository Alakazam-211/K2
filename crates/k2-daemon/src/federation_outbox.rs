//! The federation outbox's rules and its owner surface (0.47.1).
//!
//! Delivery to a peer is in order: the drain ([`crate::federation_drain`])
//! sends a peer's queue oldest first and stops at a failure, so a later
//! message never overtakes an earlier one. The field report of 12-06 was
//! the cost of that: one message the peer kept answering "not delivered"
//! (an agent whose name differed from another's only by case) held 63
//! later messages to that peer. The rules here keep order without letting
//! one message hold the rest:
//!
//! 1. **A permanent no leaves at once.** A 4xx (other than 408, 425 and
//!    429, which may pass), a decline, or a live answer whose reason can't
//!    change by trying again ([`live_reason_is_permanent`]: no such agent,
//!    no agent there, its owner said no) is dead-lettered on that try, and
//!    the drain goes on to the next message.
//! 2. **A no that may pass gives way.** When the peer itself keeps
//!    answering that this one message was not delivered for a reason that
//!    may pass (the agent couldn't be started, its terminal was stuck, a
//!    permission prompt was open), the message stays at the head and is
//!    tried again with the peer's backoff. Once the peer has said so
//!    [`GIVE_WAY_REFUSALS`] times over at least [`GIVE_WAY_AFTER_SECS`]
//!    ([`gives_way`]), it is dead-lettered with its last error and the
//!    messages behind it go on.
//! 3. **A peer that is down or busy holds its queue.** No answer, a 5xx,
//!    408, 425 or 429 says nothing about one message: the whole queue
//!    waits, in order, up to the 7-day expiry
//!    ([`k2_core::federation::outbox::MAX_QUEUED_AGE_DAYS`]).
//!
//! Every message that leaves the queue undelivered is told to the agent
//! that sent it, in one inbox note per sender per drain pass
//! ([`tell_senders`]): what it was, to whom, why, and how to send again.
//!
//! The owner's surface: `GET /cli/federation/outbox` ([`handle_outbox`]:
//! per peer the queue, its head message's tries and last error, and the
//! dead letters newest first) and `POST /cli/federation/outbox/drop`
//! ([`handle_drop`]: take one queued message out now, dead-lettered as
//! dropped, and the rest go). Both are the owner's or an Admin login's; an
//! agent's passport gets `owner_only` (the `fed.outbox.drop` card, when
//! permission cards are on).

use std::collections::BTreeMap;

use k2_core::awareness::{AgentAddress, SignalKind};
use k2_core::federation::{self, outbox, outbox_tries, PeerStore};
use k2_core::{cli_name, log_debug};

use crate::cli_response::CliResponse;

/// The peer's "not delivered" answers about one message before it gives
/// way (rule 2) ...
pub(crate) const GIVE_WAY_REFUSALS: u32 = 5;
/// ... and the least time from the first of them (one hour).
pub(crate) const GIVE_WAY_AFTER_SECS: i64 = 60 * 60;

/// The route `k2 fed outbox drop` posts to.
pub(crate) const DROP_ROUTE: &str = "/cli/federation/outbox/drop";

/// The Access Audit event of a drop.
pub(crate) const DROP_AUDIT: &str = "federation-outbox-drop";

/// A live delivery's reason (the receiver's `result.reason`) that trying
/// again can't change: dead-letter at once (rule 1). Every other reason,
/// a code we don't know too, may pass (rule 2).
pub(crate) fn live_reason_is_permanent(code: &str) -> bool {
    matches!(
        code,
        // No single agent by that name there (none, or two whose names
        // differ only by case: the 12-06 field report).
        "workspace_not_found"
            | "no_agent_mode"
            | "main_chat_missing"
            | "folder_trust_denied"
            | "shell_tab_needs_admin"
    )
}

/// An HTTP 4xx that may pass: a timeout, too early, too many requests.
/// The peer is busy, not refusing this message (rule 3).
pub(crate) fn status_may_pass(status: u16) -> bool {
    matches!(status, 408 | 425 | 429)
}

/// Rule 2: the peer refused this message often and long enough.
pub(crate) fn gives_way(t: &outbox_tries::Tries, now: chrono::DateTime<chrono::Utc>) -> bool {
    t.refusals >= GIVE_WAY_REFUSALS
        && t.first_refused_at
            .is_some_and(|first| now - first >= chrono::Duration::seconds(GIVE_WAY_AFTER_SECS))
}

/// The dead letter's reason when a head gives way.
pub(crate) fn give_way_reason(t: &outbox_tries::Tries, why: &str) -> String {
    let mins = t
        .first_refused_at
        .map(|f| (t.last_try_at - f).num_minutes().max(0))
        .unwrap_or(0);
    format!(
        "gave up: the other server refused it {} times over {mins} min (last: {why}); the messages behind it went on",
        t.refusals
    )
}

// ─────────────────────────────────────────────────────────────────────
// Telling the sender
// ─────────────────────────────────────────────────────────────────────

/// What a queued envelope says about itself: the sending workspace id
/// (`None` for the owner's own sends), the recipient's name and a short
/// preview of what it was.
fn about(bytes: &[u8]) -> Option<(Option<String>, String, String)> {
    let env: federation::FederationEnvelope = serde_json::from_slice(bytes).ok()?;
    let signal = env.payload.signal;
    let sender = match &signal.from {
        AgentAddress::Agent { workspace, .. } if !workspace.0.starts_with("peer:") => Some(workspace.0.clone()),
        _ => None,
    };
    let to = match &signal.to {
        AgentAddress::Agent { name, .. } => name.clone(),
        other => format!("{other:?}"),
    };
    let preview = match &signal.kind {
        SignalKind::Msg { text } => {
            let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            let flat = flat.trim();
            if flat.chars().count() > 120 {
                format!("\"{}...\"", flat.chars().take(120).collect::<String>())
            } else {
                format!("\"{flat}\"")
            }
        }
        SignalKind::Custom { kind, .. } if kind == federation::TRAY_SIGNAL_KIND => {
            concat!("a package (", cli_name!(), " msg --inbox-wake)").to_string()
        }
        _ => "a message of another kind".to_string(),
    };
    Some((sender, to, preview))
}

/// The workspace id of the agent that sent a queued envelope; `None` for
/// the owner's own sends (or bytes that aren't an envelope).
pub(crate) fn sender_of(bytes: &[u8]) -> Option<String> {
    about(bytes).and_then(|(sender, _, _)| sender)
}

/// Who the owners' Tickets notice about their own undelivered sends is
/// from (no brand, like the other daemon notices).
pub(crate) const OWNER_NOTICE_FROM: &str = "Federation outbox";

/// A plain-words line for a reason we know, after the reason itself.
fn explain(reason: &str) -> Option<&'static str> {
    if reason.contains("workspace_not_found") {
        Some("the other server found no single agent by that name: none, or more than one (two names that differ only by case). Ask its owner which address to use.")
    } else if reason.contains("unknown_agent") {
        Some("the other server has no agent by that name that it lets other servers reach.")
    } else if reason.contains("remote_instruction_disabled") {
        Some("that agent doesn't take messages from agents on other servers; its owner can turn on \"Let agents on other servers message this agent\".")
    } else if reason.contains("no_agent_mode") {
        Some("that workspace on the other server has no agent.")
    } else if reason.contains("main_chat_missing") {
        Some("that agent's main chat is missing on the other server; its owner picks one.")
    } else if reason.contains("folder_trust_denied") {
        Some("the other server's owner chose not to trust that agent's folder.")
    } else if reason.starts_with("expired:") {
        Some("it waited the most a message waits without being delivered.")
    } else if reason.starts_with("dropped by") {
        Some("a person on this server took it out of the queue.")
    } else {
        None
    }
}

/// The direct send's hint when the peer's live delivery failed (`k2 msg
/// agent::host` prints it): the reason, what it means where known, and
/// that nothing was queued.
pub(crate) fn live_failure_hint(target: &str, reason: &str) -> String {
    let mut h = format!("'{target}' did not take the message: {reason}.");
    if let Some(words) = explain(reason) {
        h.push(' ');
        h.push_str(&words[..1].to_uppercase());
        h.push_str(&words[1..]);
    }
    if !live_reason_is_permanent(reason) {
        h.push_str(" It may pass: send it again in a while.");
    }
    h
}

/// Tell each sending agent about its messages that left `fp`'s queue
/// undelivered: one inbox note per sender. The owner's own sends (no
/// sending workspace) get one Tickets notice for the server's Owners and
/// Admins per pass, through the daemon's owner-notice path. A note that
/// can't be written is logged; the dead letter stays either way.
pub(crate) fn tell_senders(fp: &str, gone: &[(outbox::OutboxItem, String)]) {
    if gone.is_empty() {
        return;
    }
    let host = PeerStore::load()
        .ok()
        .and_then(|s| s.get(fp).map(crate::federation_routes::peer_host))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| fp.chars().take(12).collect());
    let mut by_sender: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut owners: Vec<String> = Vec::new();
    for (item, reason) in gone {
        let Some((sender, to, preview)) = about(&item.bytes) else { continue };
        let mut entry = format!(
            "- To {to}::{host}, written {}: {preview}\n  Why: {reason}\n",
            item.signal_at.format("%Y-%m-%d %H:%M UTC")
        );
        if let Some(words) = explain(reason) {
            entry.push_str(&format!("  {words}\n"));
        }
        entry.push_str(&format!("  Id: {}\n", item.msg_uuid));
        match sender {
            Some(sender) => by_sender.entry(sender).or_default().push(entry),
            None => owners.push(entry),
        }
    }
    if !owners.is_empty() {
        let title = if owners.len() == 1 {
            format!("Not delivered: a message from this server's owner to {host}")
        } else {
            format!("Not delivered: {} messages from this server's owner to {host}", owners.len())
        };
        let body = format!(
            "This server stopped trying to deliver {}:\n\n{}\nNothing more is tried for {}. Every dead letter: {} fed outbox dead.",
            if owners.len() == 1 { "a message sent as the server's owner" } else { "messages sent as the server's owner" },
            owners.join("\n"),
            if owners.len() == 1 { "it" } else { "them" },
            cli_name!(),
        );
        if let Err(e) = crate::feedback_routes::file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], OWNER_NOTICE_FROM, &title, &body) {
            log_debug!("[federation/outbox] WARN: not-delivered notice for the owner: {e}");
        }
    }
    for (sender, entries) in by_sender {
        let Some(ws) = crate::compute_routes::ws_by_id(&sender) else {
            log_debug!("[federation/outbox] not delivered: sender workspace {sender} is not on this server; no note");
            continue;
        };
        let title = if entries.len() == 1 {
            format!("Not delivered: your message to {host}")
        } else {
            format!("Not delivered: {} of your messages to {host}", entries.len())
        };
        let body = format!(
            "This server stopped trying to deliver {}:\n\n{}\nNothing more is tried for {}. Fix what the reason says, then send again with {} msg <agent>::{host} \"...\". The server's owner sees these with {} fed outbox dead.",
            if entries.len() == 1 { "a message you sent to another server" } else { "messages you sent to another server" },
            entries.join("\n"),
            if entries.len() == 1 { "it" } else { "them" },
            cli_name!(),
            cli_name!(),
        );
        if let Err(e) = k2_core::inbox::compose(
            std::path::Path::new(&ws.path),
            &title,
            &body,
            Some("normal"),
            Some("federation"),
            Some(k2_core::brand::PRODUCT_NAME),
        ) {
            log_debug!("[federation/outbox] WARN: not-delivered note for {sender}: {e}");
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// GET /cli/federation/outbox
// ─────────────────────────────────────────────────────────────────────

/// `GET /cli/federation/outbox` — the owner's or an Admin login's
/// (dispatcher enforces). Per peer with any outbox state: how many
/// messages are queued and the oldest one's age; the head message (the
/// one every later message waits for) with its tries and last error; and
/// every dead letter, newest first.
pub fn handle_outbox() -> CliResponse {
    let store = PeerStore::load().unwrap_or_default();
    let now = chrono::Utc::now();
    let mut fps: std::collections::BTreeSet<String> = outbox::peers_with_queued().into_iter().collect();
    fps.extend(outbox::peers_with_dead());

    let mut total_queued = 0usize;
    let mut total_dead = 0usize;
    let peers: Vec<serde_json::Value> = fps
        .iter()
        .map(|fp| {
            let queued = outbox::list_for_peer_ordered(fp);
            total_queued += queued.len();
            let head = queued.first().map(|i| {
                let tries = outbox_tries::read(&i.path);
                serde_json::json!({
                    "msg_uuid": i.msg_uuid,
                    "to": about(&i.bytes).map(|(_, to, _)| to).unwrap_or_default(),
                    "age_secs": (now - i.signal_at).num_seconds().max(0),
                    "tries": tries.as_ref().map(|t| t.tries).unwrap_or(0),
                    "refusals": tries.as_ref().map(|t| t.refusals).unwrap_or(0),
                    "last_error": tries.as_ref().map(|t| t.last_error.clone()),
                    "last_try_at": tries.as_ref().map(|t| t.last_try_at.to_rfc3339()),
                })
            });
            let dead = outbox::list_dead_for_peer_newest_first(fp);
            total_dead += dead.len();
            let peer = store.get(fp);
            serde_json::json!({
                "fingerprint": fp,
                "label": peer.map(|p| p.label.clone()).unwrap_or_default(),
                "subdomain": peer.map(|p| p.subdomain.clone()).unwrap_or_default(),
                "queued": queued.len(),
                "oldest_age_secs": queued.first().map(|i| (now - i.signal_at).num_seconds().max(0)),
                "head": head,
                "dead": dead.len(),
                "dead_letters": dead
                    .iter()
                    .map(|d| serde_json::json!({
                        "msg_uuid": d.msg_uuid,
                        "reason": d.reason,
                        "dead_at": d.dead_at.to_rfc3339(),
                        "to": match &d.envelope.payload.signal.to {
                            AgentAddress::Agent { name, .. } => name.clone(),
                            _ => String::new(),
                        },
                    }))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();

    CliResponse::ok_json(
        serde_json::json!({
            "peers": peers,
            "total_queued": total_queued,
            "total_dead": total_dead,
            "give_way": { "refusals": GIVE_WAY_REFUSALS, "after_secs": GIVE_WAY_AFTER_SECS },
        })
        .to_string(),
    )
}

// ─────────────────────────────────────────────────────────────────────
// POST /cli/federation/outbox/drop
// ─────────────────────────────────────────────────────────────────────

fn refuse(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": { "code": code, "hint": hint.into() } }).to_string(),
    }
}

/// An agent's passport on the drop: the owner's or an Admin's. With
/// permission cards on, the refusal ends with the `fed.outbox.drop`
/// card's Ask with: line.
pub(crate) fn owner_only_response() -> CliResponse {
    refuse(
        "403 Forbidden",
        "owner_only",
        concat!(
            "taking a message out of the federation outbox is the server owner's or an Admin's (",
            cli_name!(),
            " fed outbox drop <id>, in their own terminal)"
        ),
    )
}

/// The drop route's door (the dispatcher's arm, after the body read): a
/// GET is 405 for everyone; the owner token or an Admin login drops; a
/// valid agent passport gets [`owner_only_response`]; anything else, 403.
pub fn drop_route(query: &str, owner_token: &str, is_post: bool, body: &[u8]) -> CliResponse {
    if !is_post {
        return CliResponse {
            status: "405 Method Not Allowed",
            content_type: "application/json",
            body: serde_json::json!({ "error": "POST required" }).to_string(),
        };
    }
    if crate::routes::http::token_is_owner_or_admin(query, owner_token) {
        let actor = crate::routes::http::actor_label(query, owner_token, None).unwrap_or_else(|| "owner-token".to_string());
        return handle_drop(body, &actor);
    }
    let presented = crate::routes::http::extract_token(query).unwrap_or("");
    if !presented.is_empty() && crate::session_token::validate_hook(presented).is_some() {
        return owner_only_response();
    }
    CliResponse::forbidden()
}

/// `POST /cli/federation/outbox/drop` `{"id": "<msg id or 8+ character
/// prefix>"}`, as the owner or an Admin login (`actor` is who, for the
/// audit). The queued message is dead-lettered as dropped (kept for
/// inspection), its sender is told, and the peer's drain is kicked so the
/// messages behind it go now. Refused while a delivery of that peer's
/// queue is running (409 `busy`: try again in a moment).
pub fn handle_drop(body: &[u8], actor: &str) -> CliResponse {
    drop_as(body, actor, None)
}

/// The `fed.outbox.drop` card's Allow: the same drop, as the person who
/// tapped, with the agent that asked recorded beside it.
pub(crate) fn drop_card(body: &[u8], actor: &str, asked_by: &str) -> CliResponse {
    drop_as(body, actor, Some(asked_by))
}

fn drop_as(body: &[u8], actor: &str, asked_by: Option<&str>) -> CliResponse {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or(serde_json::Value::Null);
    let id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    if id.is_empty() {
        return refuse(
            "400 Bad Request",
            "id_required",
            concat!("name the message: ", cli_name!(), " fed outbox drop <id> (", cli_name!(), " fed outbox shows the head's id)"),
        );
    }
    let item = match outbox::find_queued(&id) {
        Ok(i) => i,
        Err(e) => return find_refusal(&id, e),
    };
    let fp = item.peer_fingerprint.clone();
    let reason = match asked_by {
        Some(a) => format!("dropped by {actor} (asked by {a} on a permission card)"),
        None => format!("dropped by {actor}"),
    };
    let done = crate::federation_drain::with_peer_claim(&fp, || {
        // Look again under the claim: a drain that ran in between may have
        // delivered it.
        let item = outbox::find_queued(&item.msg_uuid)?;
        outbox::dead_letter(&item, &reason).map_err(|e| {
            log_debug!("[federation/outbox] WARN: drop {}: {e}", item.msg_uuid);
            outbox::FindError::NotFound
        })?;
        Ok(item)
    });
    let item = match done {
        None => {
            return refuse(
                "409 Conflict",
                "busy",
                "a delivery of that server's queue is running right now; try again in a moment",
            )
        }
        Some(Err(e)) => return find_refusal(&id, e),
        Some(Ok(item)) => item,
    };
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        DROP_AUDIT,
        actor,
        match asked_by {
            Some(a) => format!("msg={} peer={fp} askedBy={a} via=permission-card", item.msg_uuid),
            None => format!("msg={} peer={fp}", item.msg_uuid),
        },
        "-",
        "-",
        "cli",
    ));
    tell_senders(&fp, &[(item.clone(), reason)]);
    let left = outbox::list_for_peer(&fp).len();
    if left > 0 {
        crate::federation_drain::kick(&fp);
    }
    let to = about(&item.bytes).map(|(_, to, _)| to).unwrap_or_default();
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "dropped": item.msg_uuid,
            "peer": fp,
            "to": to,
            "queued": left,
            "hint": if left > 0 {
                format!("dropped; the {left} message(s) behind it to that server go now")
            } else {
                "dropped; nothing else is queued for that server".to_string()
            },
        })
        .to_string(),
    )
}

fn find_refusal(id: &str, e: outbox::FindError) -> CliResponse {
    match e {
        outbox::FindError::BadId => refuse(
            "400 Bad Request",
            "bad_id",
            format!(
                "'{}' is not a message id: give the whole id or its first {} characters ({} fed outbox)",
                crate::federation_routes::escape_capped(id, 64),
                outbox::MIN_ID_PREFIX,
                cli_name!()
            ),
        ),
        outbox::FindError::NotFound => refuse(
            "404 Not Found",
            "not_found",
            format!(
                "no queued message {}: it was delivered or already left the queue ({} fed outbox dead lists those)",
                crate::federation_routes::escape_capped(id, 64),
                cli_name!()
            ),
        ),
        outbox::FindError::Ambiguous(n) => refuse(
            "409 Conflict",
            "ambiguous_id",
            format!(
                "{n} queued messages start with {}: give more of the id",
                crate::federation_routes::escape_capped(id, 64)
            ),
        ),
    }
}

#[cfg(test)]
#[path = "federation_outbox_tests.rs"]
mod tests;
