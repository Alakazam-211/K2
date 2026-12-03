//! A1 — The `permission` / `permission.batch` arms behind
//! `overlay_routes::answer_action_card` (signature frozen; `confirmToken`,
//! `item`, `reason` and `client` come from `params`, and since 0.46.6
//! `reveal` and `mode` for a card that hands its approver a secret once,
//! `apps.user-password-reset`: `reveal: 1` says this client can show it,
//! `mode` picks one of the card's modes): the catalog floor,
//! the locked apply with the current-state check (`already_done` /
//! `stale`), single use (§4.1, §4.5, §6.1, §6.2; C12).
//!
//! The order for every item (§6.2), never cut:
//! 1. **compare-and-set** `pending|already_done → applying` in one SQL
//!    statement; zero rows → 409 `request_not_pending`, before any apply;
//! 2. **current state**: the card text hash and the action's `check` on the
//!    stored values: already in the asked-for state → `already_done`
//!    (nothing applied, "Already on"); values that moved → `stale`;
//! 3. **apply** through the route's own entry as the answerer (+ confirm);
//! 4. **close**: the card (when no item is open), `result`, the stored
//!    view, one audit line and the agent's one turn.
//!
//! A missing or refused confirm decides nothing: the request goes back to
//! its open state and the person can try again (403
//! `vault_confirm_required`, 429 `rate_limited`).

use std::collections::HashMap;

use k2_core::overlay::{CardAction, PostAuthor};
use k2_core::permission::catalog::Proof;
use k2_core::permission::request::{code, limits, PermissionRequest, RequestState};
use k2_core::permission::{audit_event, label, CARD_ACTION_BATCH};
use serde_json::json;

use super::actions::{Answerer, Applied, Check};
use super::present::{self, CardClose};
use super::store::{self, Decided};
use super::inject;
use crate::cli_response::CliResponse;

thread_local! {
    /// The request `apply` is running for (its display id): the confirm a
    /// card action takes is bound to it (`secretId`).
    static CURRENT_REQUEST: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// What `apply` hands back to the person who answered ONLY (the HTTP
    /// answer's `forYou`): never the card, the stored result or the agent's
    /// turn (`sew.owner-handoff`'s one-time link).
    static FOR_ANSWERER: std::cell::RefCell<Option<serde_json::Value>> = const { std::cell::RefCell::new(None) };
    /// Where the answering request came in (`loopback` | `lan` | `tunnel`
    /// | `app-link`), tagged by the dispatcher on `/cli/thread/*`. `None`
    /// off the dispatcher: an action that cares refuses.
    static ANSWER_INGRESS: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// The answer's `reveal` / `mode` while `apply` runs (0.46.6,
    /// `apps.user-password-reset`), checked by the action's gate first.
    static ANSWER_OPTS: std::cell::RefCell<AnswerOpts> = const { std::cell::RefCell::new(AnswerOpts { reveal: false, mode: None, always: false, always_token: None }) };
}

/// What an Allow carried beyond its label (0.46.6): `reveal` (this client
/// can show a secret to the person who answered) and the `mode` picked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AnswerOpts {
    pub reveal: bool,
    pub mode: Option<String>,
    /// The person picked the card's "from now on" option (0.46.18): an
    /// action whose standing half is the same call (`compute.packages`:
    /// `Always allow on <node>` adds to the node's list) reads it in apply.
    pub always: bool,
    /// A "from now on" that turns a switch on (0.46.20): the person's
    /// presence confirm for it (`alwaysConfirmToken`, `agent-access-on`
    /// bound to the request), beside the card's own `confirmToken`.
    pub always_token: Option<String>,
}

/// The answer `apply` is running for: `reveal` and the mode the action's
/// gate settled. Off the answer path (a test calling `apply`): nothing.
pub(crate) fn current_answer() -> AnswerOpts {
    ANSWER_OPTS.with(|c| c.borrow().clone())
}

fn truthy(v: Option<&String>) -> bool {
    v.is_some_and(|s| matches!(s.trim(), "1" | "true" | "yes"))
}

/// Run `f` with the answering request's ingress tagged (the dispatcher
/// knows it per request, as the Settings routes do).
pub(crate) fn with_ingress<T>(ingress: &str, f: impl FnOnce() -> T) -> T {
    let before = ANSWER_INGRESS.with(|c| c.replace(Some(ingress.to_string())));
    let out = f();
    ANSWER_INGRESS.with(|c| *c.borrow_mut() = before);
    out
}

/// The answering request's ingress, if the dispatcher tagged one.
pub(crate) fn answer_ingress() -> Option<String> {
    ANSWER_INGRESS.with(|c| c.borrow().clone())
}

/// A refusal that decides nothing: the request goes back to its open state
/// and the person can answer again (from the right place, or confirmed).
pub(crate) const LOOPBACK_ONLY: &str = "loopback_only";

/// The same kind of refusal for a secret the answering client can't show
/// (`apps.user-password-reset`).
pub(crate) use super::actions::password_reset::REVEAL_NEEDS_SCREEN;

/// The same for an answer the card's own rules leave to the owner (an Admin
/// allowing a chat key past the Admin ceiling, `apps.chat-key`): the card
/// stays open for the owner.
pub(crate) use super::actions::chat_cards::OWNER_IN_PERSON;
use k2_core::product_name;

/// The display id of the request being applied on this thread.
pub(crate) fn current_request() -> Option<String> {
    CURRENT_REQUEST.with(|c| c.borrow().clone())
}

/// Give the answering person (only) `v` in the answer's `forYou`.
pub(crate) fn set_for_answerer(v: serde_json::Value) {
    FOR_ANSWERER.with(|c| *c.borrow_mut() = Some(v));
}

fn take_for_answerer() -> Option<serde_json::Value> {
    FOR_ANSWERER.with(|c| c.borrow_mut().take())
}

/// The card being answered.
pub(crate) struct CardRef<'a> {
    pub conversation_id: &'a str,
    pub card_id: &'a str,
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        413 => "413 Payload Too Large",
        429 => "429 Too Many Requests",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

/// [`err`] for a hint worded as a template ([`k2_core::brand::CLI_SLOT`],
/// [`k2_core::brand::PRODUCT_SLOT`]): the hint has this server's names,
/// and the template rides beside it as `hintTemplate` for a CLI to fill
/// with its own (white-label C5). With no slot it is [`err`].
pub(crate) fn named_err(status: u16, code: &str, template: &str) -> CliResponse {
    let hint = k2_core::brand::fill_names(template);
    if hint == template {
        return err(status, code, hint);
    }
    CliResponse {
        status: status_line(status),
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint, "hintTemplate": template } }).to_string(),
    }
}

pub(crate) fn err(status: u16, code: &str, hint: impl std::fmt::Display) -> CliResponse {
    CliResponse {
        status: status_line(status),
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint.to_string() } }).to_string(),
    }
}

/// 403 `action_card_person_only` with `required` (§17.3).
pub(crate) fn below_floor(required: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": {
                "code": code::ACTION_CARD_PERSON_ONLY,
                "hint": format!("only a person with the {required} role answers this card"),
                "required": required,
            }
        })
        .to_string(),
    }
}

/// Where the answer came from (`view.answer.via`): the body's `client`
/// when it is one of the four, else the owner token is the desktop and a
/// login the web.
fn via_of(params: &HashMap<String, String>, who: &Answerer) -> String {
    match params.get("client").map(|s| s.trim()) {
        Some(c @ ("desktop" | "phone" | "web" | "terminal")) => c.to_string(),
        _ => match who {
            Answerer::OwnerToken => "desktop".to_string(),
            Answerer::Login { .. } => "web".to_string(),
            Answerer::AdminAgent(_) => "agent".to_string(),
        },
    }
}

fn who_name(who: &Answerer) -> String {
    match who {
        Answerer::OwnerToken => "owner".to_string(),
        Answerer::Login { user, .. } => user.clone(),
        Answerer::AdminAgent(a) => a.stamp(),
    }
}

fn who_label(who: &Answerer) -> (String, &'static str) {
    match who {
        Answerer::OwnerToken => ("owner".to_string(), "owner-token"),
        Answerer::Login { user, .. } => (format!("login:{user}"), "login"),
        Answerer::AdminAgent(a) => (a.stamp(), "admin-agent"),
    }
}

/// One Access Audit line (§6.5): `permission-request|answer|…` with who
/// and `via`. Lane A2 owns the Access Audit filter and the note/undo/
/// switch events; A1 writes the request and answer lines.
pub(crate) fn audit(event: &str, user: &str, via: &str, req: &PermissionRequest) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        event,
        user,
        format!("{} {} {} via={via}", req.display_id(), req.action, req.state.as_str()),
        "-",
        "-",
        "cli",
    ));
}

/// The decision a person sent for one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Allow,
    /// [`label::ALWAYS`] (K2's App cards whose held request "Let this agent
    /// manage its Apps' users" covers) or [`label::ALWAYS_CHAT_REFRESH`]
    /// (`chat.refresh`): Allow, then turn that switch on
    /// (`apps::held_cards::turn_on_always`, `chat_refresh::turn_on_always`).
    Always,
    Deny,
    Close,
}

fn decision_of(label_text: &str) -> Option<Decision> {
    match label_text {
        label::ALLOW => Some(Decision::Allow),
        label::ALWAYS | label::ALWAYS_CHAT_REFRESH | label::ALWAYS_VAULT_SEND => Some(Decision::Always),
        label::DENY => Some(Decision::Deny),
        label::CLOSE => Some(Decision::Close),
        t if t.starts_with(label::ALWAYS_PACKAGES_PREFIX) => Some(Decision::Always),
        _ => None,
    }
}

/// The person's answer to a permission or batch card.
pub(crate) fn answer(
    params: &HashMap<String, String>,
    card: CardRef<'_>,
    action: &CardAction,
    who: &Answerer,
    by: Option<PostAuthor>,
) -> CliResponse {
    let Some(answer) = params.get("answer").or_else(|| params.get("option")).map(|a| a.trim().to_string()).filter(|a| !a.is_empty())
    else {
        return err(400, "usage", "answer required");
    };
    let reqs = match store::for_card(card.conversation_id, card.card_id) {
        Ok(r) => r,
        Err(e) => return err(500, "db", e),
    };
    if reqs.is_empty() {
        return err(409, code::REQUEST_NOT_PENDING, "this card has no open request");
    }
    // 0.47.1: an agent never approves a card, least of all one its own
    // workspace raised; nothing is decided.
    if let Err(r) = super::actions::request_once::refuse_self_approval(params, &reqs) {
        return r;
    }
    // The card answer record (prd-permission-card-tiers-v1 §7.4, §9.3): a
    // client that echoes `shownSha256` must have drawn exactly these bytes;
    // a mismatch decides nothing and writes no row.
    let shown_now = crate::card_audit::shown_permission_reqs(&reqs).unwrap_or_default();
    let shown_confirmed = match crate::card_audit::check_echo(params, &shown_now, k2_core::overlay::get_thread_doc(card.conversation_id, card.card_id).ok().flatten().as_ref()) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let batch = action.id == CARD_ACTION_BATCH;
    let reason = params.get("reason").map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
    if reason.as_deref().is_some_and(|r| r.chars().count() > limits::DENY_REASON_MAX_CHARS || r.contains(['\n', '\r'])) {
        return err(400, "usage", format!("a deny reason is one line of at most {} characters", limits::DENY_REASON_MAX_CHARS));
    }
    let token = params.get("confirmToken").or_else(|| params.get("confirm_token")).map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    let via = via_of(params, who);
    let opts = AnswerOpts {
        reveal: truthy(params.get("reveal")),
        mode: params.get("mode").map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
        always: false,
        always_token: params.get("alwaysConfirmToken").map(|t| t.trim().to_string()).filter(|t| !t.is_empty()),
    };

    // What to decide: (request, decision).
    let mut targets: Vec<(PermissionRequest, Decision)> = Vec::new();
    let item = params.get("item").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let all_label = batch && item.is_none() && (answer == label::ALLOW_ALL || answer == label::DENY_ALL);
    if all_label {
        // Every open item must be at this person's floor (§4.5).
        for r in reqs.iter().filter(|r| r.is_answerable()) {
            if !present::meets_floor(present::floor_of(&r.floor), who) {
                return below_floor(present::floor_of(&r.floor).as_str());
            }
        }
        for r in reqs.iter().filter(|r| r.is_answerable()) {
            let confirm = present::find_action(&r.action).is_some_and(|a| !present::batchable(&a));
            if answer == label::ALLOW_ALL {
                // "Allow all" covers click items only; confirm items (and
                // a card that shows its approver a secret) are answered one
                // by one, as Settings does.
                if !confirm {
                    targets.push((r.clone(), Decision::Allow));
                }
            } else {
                targets.push((r.clone(), Decision::Deny));
            }
        }
        if targets.is_empty() {
            return err(409, code::REQUEST_NOT_PENDING, "nothing on this card is waiting for that answer");
        }
    } else {
        let Some(d) = decision_of(&answer) else {
            return err(400, "usage", format!("'{answer}' is not an option on this card"));
        };
        let offered = if answer == label::ALWAYS_CHAT_REFRESH {
            super::actions::chat_refresh::offers_always(&reqs[0])
        } else if answer == label::ALWAYS_VAULT_SEND {
            super::actions::vault_send::offers_always(&reqs[0])
        } else if answer.starts_with(label::ALWAYS_PACKAGES_PREFIX) {
            super::actions::compute::offers_always(&reqs[0])
        } else {
            crate::apps::held_cards::offers_always(&reqs[0])
        };
        if d == Decision::Always && (batch || !offered) {
            return err(400, "usage", format!("'{answer}' is not an option on this card"));
        }
        let target = if batch {
            let Some(id) = item.as_deref() else {
                return err(400, "usage", format!("'{answer}' on a batch card names an item"));
            };
            match reqs.iter().find(|r| r.display_id() == id || r.id.as_str() == id) {
                Some(r) => r.clone(),
                None => return err(400, "usage", format!("{id} is not on this card")),
            }
        } else {
            reqs[0].clone()
        };
        let floor = present::floor_of(&target.floor);
        if !present::meets_floor(floor, who) {
            return below_floor(floor.as_str());
        }
        targets.push((target, d));
    }

    let single = !batch;
    let mut decided: Vec<PermissionRequest> = Vec::new();
    let mut decisions: Vec<Decision> = Vec::new();
    for (req, d) in targets {
        match decide_one(&req, d, who, &via, token.as_deref(), reason.as_deref(), &opts, single.then_some(&card)) {
            Ok(done) => {
                decided.push(done);
                decisions.push(d);
            }
            // One item of an "Allow all"/"Deny all" lost a race: skip it.
            Err(_) if all_label => {}
            Err(r) => return r,
        }
    }
    if decided.is_empty() {
        return err(409, code::REQUEST_NOT_PENDING, "someone answered first, or the request closed");
    }
    // A refresh moved this Thread (and its requests) to the new chat's key
    // while it applied: the card is there now. Read fresh: on a batch card the
    // refresh may not have been the first item decided.
    let conversation_id = decided
        .first()
        .and_then(|r| store::get(r.id.as_str()).ok().flatten())
        .and_then(|r| r.conversation_id)
        .unwrap_or_else(|| card.conversation_id.to_string());
    let cb = present::refresh_card(&conversation_id, card.card_id, CardClose::Answer { label: &answer, by });
    let (user, kind) = who_label(who);
    let approver = crate::card_audit::Approver::from_answerer(who);
    for (r, d) in decided.iter().zip(decisions.iter()) {
        audit(audit_event::ANSWER, &user, kind, r);
        // One answer-record row per decided item (§7.3).
        let mut row = crate::card_audit::permission_row(k2_core::card_answers::event::ANSWERED, r, &approver, Some(params));
        row.card_id = Some(card.card_id.to_string());
        row.shown_confirmed = shown_confirmed;
        let label_text = match d {
            Decision::Deny if all_label => label::DENY_ALL,
            Decision::Allow if all_label => label::ALLOW_ALL,
            _ => answer.as_str(),
        };
        row.answer_sha256 = Some(k2_core::card_answers::sha256_hex(label_text.as_bytes()));
        let standing = present::find_action(&r.action).is_some_and(|a| matches!(a.spec.grant, k2_core::permission::catalog::Grant::Standing));
        row.decision = match d {
            Decision::Deny => "denied",
            Decision::Close => "closed",
            Decision::Always => "approved_standing",
            Decision::Allow => "approved",
        }
        .into();
        row.outcome = crate::card_audit::permission_outcome(r.state).into();
        row.grant = match (d, r.state) {
            (Decision::Always, RequestState::Approved) => "until_revoked",
            (Decision::Allow, RequestState::Approved) if standing => "until_revoked",
            (Decision::Allow, RequestState::Approved) => "once",
            _ => "none",
        }
        .into();
        crate::card_audit::write(&row);
        inject::send_outcome(r);
    }
    let (status, seq) = match &cb {
        Some(cb) => (cb.doc.choice.as_ref().map(|c| c.status.clone()).unwrap_or_default(), cb.seq),
        None => (String::new(), 0),
    };
    let result = match (&cb, single) {
        (_, true) => present::result_for(&decided[0]),
        (Some(cb), false) => cb.doc.choice.as_ref().and_then(|c| c.action.as_ref()).and_then(|a| a.result.clone()).unwrap_or(json!(null)),
        (None, false) => json!(null),
    };
    let mut out = json!({
        "ok": true,
        "id": card.card_id,
        "seq": seq,
        "kind": "choice",
        "status": status,
        "answer": answer,
        "action": { "id": action.id, "result": result },
        "decided": decided.iter().map(|r| json!({ "id": r.display_id(), "state": r.state.as_str() })).collect::<Vec<_>>(),
    });
    // Only this HTTP answer carries it (never the card or the agent's turn).
    if let Some(v) = take_for_answerer() {
        out["forYou"] = v;
    }
    CliResponse::ok_json(out.to_string())
}

/// A person dismissed a permission or batch card without answering it
/// (prd-popup-close-and-card-dismiss-v1 B6): every open request on it turns
/// `dismissed` (each its own compare-and-set), nothing is applied and
/// nothing is denied (no `on_denied`: a held compute request, an incoming
/// secret or a Garden ask stays open in Settings; no re-ask block). The
/// person must be at the floor of every open request, as for Deny all. One
/// `permission-answer` audit line per request says `dismissed`, and the
/// agent gets one `[permission:]` turn each.
pub(crate) fn dismiss(
    params: &HashMap<String, String>,
    card: CardRef<'_>,
    action: &CardAction,
    who: &Answerer,
    by: Option<PostAuthor>,
    reason: Option<&str>,
) -> CliResponse {
    let reqs = match store::for_card(card.conversation_id, card.card_id) {
        Ok(r) => r,
        Err(e) => return err(500, "db", e),
    };
    let open: Vec<&PermissionRequest> = reqs.iter().filter(|r| r.is_answerable()).collect();
    if open.is_empty() {
        return err(409, code::REQUEST_NOT_PENDING, "nothing on this card is waiting for an answer");
    }
    for r in &open {
        if !present::meets_floor(present::floor_of(&r.floor), who) {
            return below_floor(present::floor_of(&r.floor).as_str());
        }
    }
    let via = via_of(params, who);
    let by_name = who_name(who);
    let now = k2_core::overlay::now_secs();
    let mut decided: Vec<PermissionRequest> = Vec::new();
    for r in open {
        match store::cas_open_to(r.id.as_str(), RequestState::Dismissed) {
            Ok(true) => {}
            // Someone answered it first: it keeps that answer.
            Ok(false) => continue,
            Err(e) => return err(500, "db", e),
        }
        let msg = "Dismissed: nothing was applied.";
        if let Err(e) = store::decide(r.id.as_str(), &Decided { state: RequestState::Dismissed, by: Some(&by_name), via: Some(&via), reason, message: Some(msg), at: now }) {
            return err(500, "db", e);
        }
        match store::get(r.id.as_str()) {
            Ok(Some(done)) => decided.push(done),
            Ok(None) => return err(500, "db", "the request vanished"),
            Err(e) => return err(500, "db", e),
        }
    }
    if decided.is_empty() {
        return err(409, code::REQUEST_NOT_PENDING, "someone answered first, or the request closed");
    }
    let cb = present::refresh_card(card.conversation_id, card.card_id, CardClose::Dismiss { by, reason });
    let (user, kind) = who_label(who);
    let approver = crate::card_audit::Approver::from_answerer(who);
    for r in &decided {
        audit(audit_event::ANSWER, &user, kind, r);
        // A person closed it without answering: a `closed` row by them.
        let mut row = crate::card_audit::permission_row(k2_core::card_answers::event::CLOSED, r, &approver, Some(params));
        row.card_id = Some(card.card_id.to_string());
        row.decision = "closed".into();
        crate::card_audit::write(&row);
        inject::send_outcome(r);
    }
    let (status, closed_as, seq) = match &cb {
        Some(cb) => {
            let c = cb.doc.choice.as_ref();
            (c.map(|c| c.status.clone()).unwrap_or_default(), c.and_then(|c| c.closed_as.clone()), cb.seq)
        }
        None => (String::new(), None, 0),
    };
    CliResponse::ok_json(
        json!({
            "ok": true,
            "id": card.card_id,
            "seq": seq,
            "kind": "choice",
            "status": status,
            "closedAs": closed_as,
            "action": { "id": action.id },
            "decided": decided.iter().map(|r| json!({ "id": r.display_id(), "state": r.state.as_str() })).collect::<Vec<_>>(),
        })
        .to_string(),
    )
}

/// Decide one request: the compare-and-set, the current-state check, the
/// apply, the stored decision. Returns the request as decided. `single`:
/// the card is this request's alone, so the "applying" view is drawn.
#[allow(clippy::too_many_arguments)]
fn decide_one(
    req: &PermissionRequest,
    d: Decision,
    who: &Answerer,
    via: &str,
    token: Option<&str>,
    reason: Option<&str>,
    opts: &AnswerOpts,
    single: Option<&CardRef<'_>>,
) -> Result<PermissionRequest, CliResponse> {
    let now = k2_core::overlay::now_secs();
    let by = who_name(who);
    let registered = present::find_action(&req.action);
    let prior = req.state;
    let record = |state: RequestState, message: Option<&str>, reason: Option<&str>| -> Result<PermissionRequest, CliResponse> {
        store::decide(req.id.as_str(), &Decided { state, by: Some(&by), via: Some(via), reason, message, at: now })
            .map_err(|e| err(500, "db", e))?;
        store::get(req.id.as_str()).map_err(|e| err(500, "db", e))?.ok_or_else(|| err(500, "db", "the request vanished"))
    };

    if d == Decision::Deny {
        if !store::cas_open_to(req.id.as_str(), RequestState::Denied).map_err(|e| err(500, "db", e))? {
            return Err(err(409, code::REQUEST_NOT_PENDING, "someone answered first, or the request closed"));
        }
        let msg = match reason {
            Some(r) => format!("Denied: {r}"),
            None => "Denied.".to_string(),
        };
        let denied = record(RequestState::Denied, Some(&msg), reason)?;
        // A Garden card's Deny is "Not now" / "Keep it" (prd-garden-access-v1
        // §1.5): stored in its asks table; a no-op for every other action.
        crate::zen_garden_cards::on_denied(&denied);
        // A held compute node request's card: Deny denies that request
        // too, through Settings' own deny entry, as this person (0.46.9).
        super::actions::compute::on_denied(&denied.action, denied.held_ref.as_deref().unwrap_or(""), who, reason);
        // A held App request's card (0.46.17): Deny denies that request
        // too, through `/cli/app/deny`, as this person.
        crate::apps::held_cards::on_denied(&denied, who, reason);
        // A secret another agent sent (0.46.10): Deny declines the delivery,
        // through the decide route's own entry, as this person.
        super::actions::vault_incoming::on_denied(&denied, who);
        // A Postal friend request (0.46.16): Deny rejects it, as this person.
        super::actions::postal::on_denied(&denied, who);
        return Ok(denied);
    }

    // A confirm action needs its Settings confirm before anything moves.
    let confirm = registered.as_ref().is_some_and(|r| matches!(present::proof_for(r.spec, &present::ctx_of(req)), Proof::SettingsConfirm { .. }));
    if matches!(d, Decision::Allow | Decision::Always) && confirm && token.is_none() {
        return Err(err(403, code::VAULT_CONFIRM_REQUIRED, "this action takes the same confirm as Settings: confirm, then answer with confirmToken"));
    }
    // A card that shows its approver a secret (0.46.6): the mode must be
    // one it offers now, and a password or a link needs a client that can
    // show it. Refused here, before anything is decided.
    let mut applied_opts = AnswerOpts { always: d == Decision::Always, ..AnswerOpts::default() };
    if matches!(d, Decision::Allow | Decision::Always) && super::actions::password_reset::is_reveal(&req.action) {
        let mode = super::actions::password_reset::gate_answer(req, opts.mode.as_deref(), opts.reveal, via)?;
        applied_opts = AnswerOpts { reveal: opts.reveal, mode: Some(mode), always: d == Decision::Always, always_token: None };
    }
    // A join link's line (0.47.1): the same screen rule, before anything
    // is decided.
    if matches!(d, Decision::Allow | Decision::Always) && super::actions::compute_join_links::is_reveal(&req.action) {
        if !(opts.reveal && !matches!(via, "phone" | "terminal")) {
            return Err(err(403, REVEAL_NEEDS_SCREEN, super::actions::compute_join_links::REVEAL_HINT));
        }
        applied_opts.reveal = true;
    }

    // `publish.pin`: Allow never carries a PIN. The site must have one first,
    // from K2's own form. Refused here, before anything is decided.
    if matches!(d, Decision::Allow | Decision::Always) {
        super::actions::publish::gate_answer(req)?;
        // `compute.git-access-setup` (0.46.10): the same for the server's
        // GitHub credential; K2's own form on the card sets it first.
        super::actions::compute::gate_git_setup(req)?;
        // `postal.pair.accept` with a pairing code (0.46.16): the code goes
        // through K2's own form on the card first, as this person.
        super::actions::postal::gate_answer(req)?;
        // `workspace.api-key` (0.47.1, N6): the key goes through K2's own
        // form on the card first, never through Allow.
        super::actions::owner_cards::gate_answer(req)?;
    }

    // 1. The compare-and-set, before any apply (C12).
    if !store::cas_open_to(req.id.as_str(), RequestState::Applying).map_err(|e| err(500, "db", e))? {
        return Err(err(409, code::REQUEST_NOT_PENDING, "someone answered first, or the request closed"));
    }
    let Some(registered) = registered else {
        return record(RequestState::Stale, Some(concat!(product_name!(), " no longer offers this request")), None);
    };

    // 2. The current state, on the stored values and the stored text.
    let ctx = present::ctx_of(req);
    // `sudo.run` (0.47.1): root runs the stored argv, so the stored values
    // must still be the ones asked (their hash at the ask).
    if req.action == super::actions::sudo_run::ACTION
        && req.params.as_object().map(k2_core::permission::request::params_hash).as_deref() != Some(req.params_hash.as_str())
    {
        return record(RequestState::Stale, Some("the card's values changed after it was asked; nothing ran"), None);
    }
    if present::text_hash_of(registered.spec, &ctx) != req.text_hash {
        // `vault.grant-compute`'s words name the secret as the vault has it
        // now: say why (gone, off the list), not only that they changed.
        let why = super::actions::vault_grant_compute::stale_why(&req.action, &ctx);
        return record(RequestState::Stale, Some(why.as_deref().unwrap_or("the card's wording changed after it was asked")), None);
    }
    match registered.check_named(&ctx) {
        Check::AlreadyDone => {
            let on = present::on_word(registered.spec.direction);
            let msg = format!("Already {on}. Nothing was applied.");
            let msg = msg[..1].to_uppercase() + &msg[1..];
            return record(RequestState::AlreadyDone, Some(&msg), None);
        }
        Check::Moved(why) | Check::Unavailable { why, .. } => return record(RequestState::Stale, Some(&why), None),
        Check::Needed => {}
    }
    if d == Decision::Close {
        // `Close` answers an already-done card; this one isn't any more.
        store::revert_applying(req.id.as_str(), prior).map_err(|e| err(500, "db", e))?;
        return Err(err(400, "usage", "'Close' is not an option on this card: it needs an answer again"));
    }

    // "Applying…" (the card still pending, same id and seq) only once the
    // check passed: the card is on the asking agent's Thread, and an
    // earlier flip told it when to swap the version under the check
    // (security review finding 1).
    if matches!(d, Decision::Allow | Decision::Always) {
        if let Some(card) = single {
            if let Some(view) = store::get(req.id.as_str()).ok().flatten().and_then(|r| present::view_for(&[r], false, None)) {
                if let Err(e) = crate::overlay_routes::update_action_view(card.conversation_id, card.card_id, view) {
                    k2_core::log_debug!("[permission] applying view for {}: {e}", req.id);
                }
            }
        }
    }

    // 3. The apply, through the route's own entry, as the answerer.
    CURRENT_REQUEST.with(|c| *c.borrow_mut() = Some(req.display_id().to_string()));
    ANSWER_OPTS.with(|c| *c.borrow_mut() = applied_opts);
    let applied = registered.apply_named(&ctx, who, token);
    ANSWER_OPTS.with(|c| *c.borrow_mut() = AnswerOpts::default());
    CURRENT_REQUEST.with(|c| *c.borrow_mut() = None);
    match applied {
        Applied::Done { message } => {
            let w = present::words(registered.spec, &ctx);
            let mut msg = if message.trim().is_empty() {
                match registered.spec.grant {
                    k2_core::permission::catalog::Grant::Standing => format!("Allowed. Turn it off again in {}.", w.settings_path),
                    k2_core::permission::catalog::Grant::OneTime => "Allowed.".to_string(),
                }
            } else {
                message
            };
            // `compute.packages`: "Always allow on <node>" was the apply
            // itself (it read `always`); there is no second write.
            if d == Decision::Always && req.action != super::actions::compute::PACKAGES.id {
                // The one-off is done; the switch is a second write through
                // the Settings route, as this person. Its refusal never
                // undoes the one-off: the card says what happened.
                // 0.46.20: the standing switch is a loosening: the loosening
                // gate first (the person's confirm for this card; the vault
                // send allowlist only at the desktop).
                let gate_toggle = if req.action == super::actions::chat_refresh::REFRESH.id {
                    Some("chat_refresh")
                } else if req.action == super::actions::vault_send::ACTION {
                    None
                } else {
                    Some("app_users")
                };
                // Its own confirm (`alwaysConfirmToken`); a click card's
                // one `confirmToken` serves when nothing else took it.
                let presence = opts.always_token.as_deref().or(token);
                let turned = match crate::agent_access::presence::always_gate(gate_toggle, &ctx.workspace_id, who, presence, req.display_id()) {
                    Err(e) => Err(e),
                    Ok(()) if req.action == super::actions::chat_refresh::REFRESH.id => super::actions::chat_refresh::turn_on_always(&ctx, who),
                    Ok(()) if req.action == super::actions::vault_send::ACTION => super::actions::vault_send::turn_on_always(&ctx, who),
                    Ok(()) => crate::apps::held_cards::turn_on_always(&ctx, who),
                };
                match turned {
                    Ok(line) => msg = format!("{msg} {line}"),
                    Err(e) => msg = format!("{msg} The switch was not turned on: {e}"),
                }
            }
            record(RequestState::Approved, Some(&msg), None)
        }
        Applied::Refused { code: c, message }
            if c == code::VAULT_CONFIRM_REQUIRED
                || c == "rate_limited"
                || c == LOOPBACK_ONLY
                || c == REVEAL_NEEDS_SCREEN
                || c == OWNER_IN_PERSON
                || c == super::actions::owner_cards::PRINCIPAL_NOT_YOU
                || (c == crate::agent_access::DESKTOP_ONLY && req.action == super::actions::vault_grant_compute::ACTION) =>
        {
            store::revert_applying(req.id.as_str(), prior).map_err(|e| err(500, "db", e))?;
            let status = if c == "rate_limited" { 429 } else { 403 };
            Err(err(status, &c, message))
        }
        Applied::Refused { message, .. } => record(RequestState::Failed, Some(&message), None),
    }
}

/// Close open requests for the daemon (no person): the agent withdrew
/// them (`cancelled`), their time ran out (`expired`) or a permission-cards
/// switch turned off (`closed`, §2.5). Each request wins its own
/// compare-and-set; its card is refreshed (voided / expired when nothing on
/// it stays open) and the agent gets one turn (none for `cancelled`).
/// Returns the requests closed here.
pub(crate) fn close_open(reqs: &[PermissionRequest], to: RequestState, message: &str) -> Vec<PermissionRequest> {
    debug_assert!(matches!(to, RequestState::Cancelled | RequestState::Expired | RequestState::Closed));
    let now = k2_core::overlay::now_secs();
    let mut closed = Vec::new();
    let mut cards: Vec<(String, String)> = Vec::new();
    for req in reqs {
        match store::cas_open_to(req.id.as_str(), to) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                k2_core::log_debug!("[permission] close {}: {e}", req.id);
                continue;
            }
        }
        if let Err(e) = store::decide(req.id.as_str(), &Decided { state: to, by: None, via: None, reason: None, message: Some(message), at: now }) {
            k2_core::log_debug!("[permission] close {}: {e}", req.id);
        }
        if let (Some(c), Some(k)) = (req.conversation_id.clone(), req.card_id.clone()) {
            if !cards.contains(&(c.clone(), k.clone())) {
                cards.push((c, k));
            }
        }
        if let Ok(Some(r)) = store::get(req.id.as_str()) {
            closed.push(r);
        }
    }
    for (c, k) in &cards {
        present::refresh_card(c, k, if to == RequestState::Expired { CardClose::Expire } else { CardClose::Void });
    }
    let k2 = crate::card_audit::Approver::k2();
    for r in &closed {
        audit(audit_event::ANSWER, "k2", "daemon", r);
        // K2 closed it unanswered (withdrawn, expired, switch off).
        let mut row = crate::card_audit::permission_row(k2_core::card_answers::event::CLOSED, r, &k2, None);
        row.decision = "closed".into();
        crate::card_audit::write(&row);
        inject::send_outcome(r);
    }
    closed
}

/// The switch-off close (§2.5): every open request on this server (or of
/// one workspace, when its agent switch turned off) closes with one turn
/// each. Called from the settings write path (lane B wires it into the
/// `permissionCards` setting and `agent-access/set toggle=permission_cards`),
/// so it runs headless.
pub(crate) fn close_for_switch_off(workspace_id: Option<&str>) -> usize {
    match store::open(workspace_id) {
        Ok(reqs) => close_open(&reqs, RequestState::Closed, "Closed: permission cards were turned off.").len(),
        Err(e) => {
            k2_core::log_debug!("[permission] switch-off close: {e}");
            0
        }
    }
}
