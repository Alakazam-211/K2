//! The email approval card (prd-permission-card-tiers-v1 §2.5
//! `send_confirm`, 0.46.20): an agent's email held for
//! approval (`agentSend: approval`) also goes on the agent's main Thread as
//! a **general** card, beside Settings → Cores → Email Hosting → Approvals.
//!
//! - **What it shows**: the same draft Settings shows (from and as whom,
//!   to, cc, bcc, Reply-To, subject, the send-after time, the files by name
//!   and size, the body as plain text) and that the agent wrote it. The
//!   draft sits in one code fence longer than any backtick run in it, so a
//!   link in the body is text, never a link, and no picture is loaded.
//!   Options: [`APPROVE`], [`DENY`]. **Only an owner or admin viewer
//!   (`cards=2` or more) gets the draft**, put in place of the stored words
//!   per viewer, server side (`permission::view::Seen`, [`draft_for`]). The
//!   card's stored words are a stub with no subject, text or address
//!   ([`stub_prompt`]): what an older client, a Member, an agent and every
//!   push see (the Steward's ruling, 12-01).
//! - **What it binds**: `message_sha256` ([`message_sha256`]) over
//!   everything that changes what gets sent: from, to, cc, bcc (the
//!   agent's and the owner's always-BCC), Reply-To, subject, the body's
//!   bytes, each file's name, type, size and content hash, and the
//!   send-after time. It rides in the card's action params, so the served
//!   `shownSha256` covers it, and an answer to a card whose message changed
//!   since decides nothing: K2 puts up a card for the message as it is now.
//! - **One decision, both places**: the card's answer runs the Approvals
//!   routes' own entries as the person ([`run_card`]); a decision made
//!   anywhere else (Settings, the CLI, an IT agent, the 7-day auto-deny)
//!   closes the card ([`on_decided`], called by the outbound store's every
//!   `pending` transition). After a decision the card keeps only its
//!   header and the decision, never the text ([`shrink`]), on every client.
//! - **Who**: the owner token or an Owner or Admin login (the Approvals
//!   route's floor), never an agent, a K2 terminal, a widget or an App
//!   guest. Guests never see it: it is an action card (every guest door
//!   drops it without `cards=3`, and `cards=3` gives them the stub).
//! - **When**: with the card tiers on and the agent's general cards on
//!   (both switches), for an agent's own message: never an App
//!   notification, a one-time-link mail, a forward or a reply whose
//!   original the sender check didn't clear (those are decided in Settings
//!   only). Never while an admin `mail.approve` card waits for the same
//!   message, and that card can't be asked while this one waits (one open
//!   approval card per message, the Steward's ruling C).
//! - **The push** names no part of the message ([`push_preview`]).
//!
//! `mail_send_cards` (0347) links the message to its card. The answer
//! record keeps hashes and the decision, never the message.

use std::cell::RefCell;

use k2_core::db::schema::MailOutbound;
use k2_core::overlay::{self, CardAction, CardCallback, OverlayDoc};
use serde_json::{json, Value as J};

use crate::mail::send::{self, DbOutboundStore, OutboundMessage, OutboundStore};

/// The card action id (a K2 action card, tier general).
pub(crate) const ACTION: &str = "mail.send-confirm";
/// The general kind (`cardKind`, `choice.general.kind`).
pub(crate) const KIND: &str = "send_confirm";
/// The first option: approve and send.
pub(crate) const APPROVE: &str = "Approve and send";
/// The second option.
pub(crate) const DENY: &str = "Deny";
/// At most this many characters of the body on the card; the rest is read
/// in Settings (the hash still covers all of it).
pub(crate) const BODY_SHOWN_MAX: usize = 20_000;
/// The whole preview a push about the card carries.
pub(crate) const PUSH_LINE: &str = "wants to send an email: approve or deny it";
/// The Settings page that also decides it.
pub(crate) const SETTINGS: &str = "Settings → Cores → Email Hosting → Approvals";

thread_local! {
    /// The message the card's own answer is deciding now: [`on_decided`]
    /// leaves that card to the answer route.
    static DECIDING: RefCell<Option<String>> = const { RefCell::new(None) };
}

struct Deciding;

impl Deciding {
    fn set(id: &str) -> Self {
        DECIDING.with(|d| *d.borrow_mut() = Some(id.to_string()));
        Deciding
    }
}

impl Drop for Deciding {
    fn drop(&mut self) {
        DECIDING.with(|d| *d.borrow_mut() = None);
    }
}

fn deciding(id: &str) -> bool {
    DECIDING.with(|d| d.borrow().as_deref() == Some(id))
}

/// The hash of everything that changes what gets sent.
pub(crate) fn message_sha256(msg: &OutboundMessage, send_after: Option<i64>) -> String {
    let files: Vec<J> = msg
        .attachments
        .iter()
        .map(|a| json!({ "name": a.filename, "type": a.content_type, "size": a.size(), "sha256": a.sha256 }))
        .collect();
    let v = json!({
        "v": 1,
        "from": msg.from,
        "fromName": msg.from_name,
        "to": msg.to,
        "cc": msg.cc,
        "bcc": msg.bcc,
        "policyBcc": msg.policy_bcc,
        "replyTo": msg.reply_to,
        "subject": msg.subject,
        "body": send::sha256_hex(msg.text_body.as_bytes()),
        "files": files,
        "sendAfter": send_after,
        "inReplyTo": msg.in_reply_to,
        "references": msg.references,
        "replySource": msg.reply_source,
    });
    send::sha256_hex(v.to_string().as_bytes())
}

/// One header value on one line (control characters as spaces).
fn flat(s: &str) -> String {
    visible(&s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>()).trim().to_string()
}

fn list(v: &[String]) -> String {
    v.iter().map(String::as_str).map(flat).collect::<Vec<_>>().join(", ")
}

/// The draft's header lines, as Settings shows them.
fn header_lines(msg: &OutboundMessage, send_after: Option<i64>) -> Vec<String> {
    let mut out = Vec::new();
    match msg.from_name.as_deref().map(flat).filter(|n| !n.is_empty()) {
        Some(name) => out.push(format!("From: {name} <{}>", flat(&msg.from))),
        None => out.push(format!("From: {}", flat(&msg.from))),
    }
    out.push(format!("To: {}", list(&msg.to)));
    if !msg.cc.is_empty() {
        out.push(format!("Cc: {}", list(&msg.cc)));
    }
    if !msg.bcc.is_empty() {
        out.push(format!("Bcc: {}", list(&msg.bcc)));
    }
    if !msg.policy_bcc.is_empty() {
        out.push(format!("Bcc (your always-BCC rule): {}", list(&msg.policy_bcc)));
    }
    if !msg.reply_to.is_empty() {
        out.push(format!("Reply-To: {}", list(&msg.reply_to)));
    }
    out.push(format!("Subject: {}", flat(&msg.subject)));
    if let Some(t) = send_after {
        out.push(format!("Sends after: {}", crate::mail::schedule::format_send_after(t)));
    }
    for f in &msg.attachments {
        out.push(format!("File: {} ({} bytes)", flat(&f.filename), f.size()));
    }
    out
}

/// A code fence longer than any run of backticks in `text` (at least 3):
/// nothing inside can close it.
fn fence_for(text: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

fn fenced(text: &str) -> String {
    let f = fence_for(text);
    format!("{f}text\n{text}\n{f}")
}

/// The card's words while it waits: the draft, in one fence.
pub(crate) fn prompt(agent: &str, msg: &OutboundMessage, send_after: Option<i64>) -> String {
    let body = send::text_for_approver(msg);
    let cut = too_long(msg);
    let shown: String = visible(&body.chars().take(BODY_SHOWN_MAX).collect::<String>());
    let mut draft = header_lines(msg, send_after).join("\n");
    draft.push_str("\n\nText:\n");
    draft.push_str(&shown);
    let mut out = format!(
        "**{agent} wants to send this email.** {agent} wrote it; nothing leaves until you approve it.\n\n{}",
        fenced(&draft)
    );
    if cut {
        out.push_str(&format!("\n\nOnly the first {BODY_SHOWN_MAX} characters are shown here, so it is approved in {SETTINGS} only (Deny works here)."));
    }
    if !msg.attachments.is_empty() {
        out.push_str(&format!("\n\nThe files leave as listed. Open them in {SETTINGS} before you approve."));
    }
    out
}

/// The body is longer than the card shows: Approve is Settings' only.
pub(crate) fn too_long(msg: &OutboundMessage) -> bool {
    send::text_for_approver(msg).chars().count() > BODY_SHOWN_MAX
}

/// The body with the characters a reader can't see shown as `[U+XXXX]`:
/// direction overrides and isolates, zero-width characters, the byte-order
/// mark and control characters other than a line break or a tab. What the
/// person reads is then what leaves.
pub(crate) fn visible(text: &str) -> String {
    text.chars()
        .map(|c| {
            let hidden = matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}' | '\u{061C}')
                || (c.is_control() && c != '\n' && c != '\t');
            if hidden {
                format!("[U+{:04X}]", c as u32)
            } else {
                c.to_string()
            }
        })
        .collect()
}

/// "1 recipient", "3 recipients".
fn recipients(msg: &OutboundMessage) -> String {
    match msg.all_recipients().len() {
        1 => "1 recipient".to_string(),
        n => format!("{n} recipients"),
    }
}

/// The words stored on the card while it waits: what every viewer who
/// can't approve it sees (an older client, `cards` below 2, a Member, an
/// agent): no subject, no text, no address (the Steward's ruling, 12-01).
/// An owner or admin viewer gets the draft in its place, server side
/// ([`draft_for`] through `permission::view::Seen`).
pub(crate) fn stub_prompt(agent: &str, msg: &OutboundMessage) -> String {
    format!("An email from {agent} is waiting for approval (to {}, subject hidden). Open {SETTINGS}.", recipients(msg))
}

/// The stored words once decided: no subject, no text, no address.
pub(crate) fn decided_stub(agent: &str, msg: &OutboundMessage, decision: &str) -> String {
    format!("An email from {agent} to {}: {decision}.", recipients(msg))
}

/// The draft an owner or admin viewer gets in place of the stored words:
/// the whole draft while the message waits, its header and the decision
/// once decided. None when the card isn't an email card or the message
/// can't be read (the stored words stand).
pub(crate) fn draft_for(doc: &OverlayDoc) -> Option<Draft> {
    let c = doc.choice.as_ref().filter(|c| is_ours(c))?;
    let id = c.action.as_ref()?.params["message"].as_str()?;
    let store = DbOutboundStore::default();
    let row = store.load(id).ok().flatten()?;
    let msg = store.load_message(id).ok()?;
    let agent = crate::permission::present::workspace_handle(&row.owner_project_id);
    Some(if row.status == "pending" && c.status == "pending" {
        Draft { words: prompt(&agent, &msg, row.send_after), sha256: Some(message_sha256(&msg, row.send_after)) }
    } else {
        Draft { words: shrunk_prompt(&agent, &msg, row.send_after, &decision_of(&row)), sha256: None }
    })
}

/// What an owner or admin viewer gets in place of the stored stub.
pub(crate) struct Draft {
    /// The draft (waiting) or its header and the decision (decided).
    pub words: String,
    /// While it waits: the hash of the message the draft shows, served as
    /// `choice.general.draftSha256`; Approve and send must echo it
    /// (`draftSha256`), the proof the draft was shown ([`require_seen`]).
    pub sha256: Option<String>,
}

/// The refusal for an Approve that didn't come from a view of the draft
/// (an older client, the stub, a stale or wrong hash).
pub(crate) fn not_shown() -> String {
    format!("Open {SETTINGS} to read it first: this view didn't show the email, so it can't be approved here (Deny works here)")
}

/// Approve and send needs the hash of the draft as it is now, echoed from
/// the draft view (`draftSha256`); a stub shows none. Deny needs nothing
/// (refusing an email nobody saw is safe).
pub(crate) fn require_seen(params: &J, answer: &str, echoed: Option<&str>) -> Result<(), String> {
    if answer != APPROVE {
        return Ok(());
    }
    let id = params["message"].as_str().ok_or("the card names no email")?;
    let store = DbOutboundStore::default();
    let row = store.load(id)?.ok_or_else(|| format!("no held email {id}"))?;
    let msg = store.load_message(id)?;
    match echoed.map(str::trim) {
        Some(e) if !e.is_empty() && e.eq_ignore_ascii_case(&message_sha256(&msg, row.send_after)) => Ok(()),
        _ => Err(not_shown()),
    }
}

/// The card's words once decided: the header and the decision, never the
/// text.
pub(crate) fn shrunk_prompt(agent: &str, msg: &OutboundMessage, send_after: Option<i64>, decision: &str) -> String {
    format!("**{agent}'s email: {decision}.**\n\n{}", fenced(&header_lines(msg, send_after).join("\n")))
}

/// Who decided, as the outbox records it, for a person to read.
fn decider(row: &MailOutbound) -> String {
    let d = row.decided_by.as_deref().unwrap_or("");
    let d = d.strip_prefix("owner:").or_else(|| d.strip_prefix("user:")).unwrap_or(d);
    if d.is_empty() || d == crate::session_author::OWNER_TOKEN {
        "the owner".to_string()
    } else {
        d.to_string()
    }
}

/// The decision a closed card states, from the outbox row.
pub(crate) fn decision_of(row: &MailOutbound) -> String {
    match row.status.as_str() {
        "pending" => format!("closed without a decision; decide it in {SETTINGS}"),
        "denied" if row.decided_by.as_deref() == Some("system:expired") => "denied: nobody decided it within 7 days".to_string(),
        "denied" => format!("denied by {}", decider(row)),
        "scheduled" => match row.send_after {
            Some(t) => format!("approved by {}; it leaves after {}", decider(row), crate::mail::schedule::format_send_after(t)),
            None => format!("approved by {}", decider(row)),
        },
        "failed" => format!("approved by {}, but sending it failed (see {} mail outbox)", decider(row), k2_core::brand::CLI_NAME),
        _ => format!("approved by {}", decider(row)),
    }
}

// ── mail_send_cards (0347) ──────────────────────────────────────────

/// One message's card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub outbound_id: String,
    pub project_id: String,
    pub conversation_id: String,
    pub card_id: String,
    pub message_sha256: String,
    pub closed_at: Option<i64>,
}

pub(crate) fn link_of(outbound_id: &str) -> Option<Link> {
    let db = k2_core::db::try_shared()?;
    let conn = db.lock();
    conn.query_row(
        "SELECT outbound_id, project_id, conversation_id, card_id, message_sha256, closed_at FROM mail_send_cards WHERE outbound_id = ?1",
        rusqlite::params![outbound_id],
        |r| {
            Ok(Link {
                outbound_id: r.get(0)?,
                project_id: r.get(1)?,
                conversation_id: r.get(2)?,
                card_id: r.get(3)?,
                message_sha256: r.get(4)?,
                closed_at: r.get(5)?,
            })
        },
    )
    .ok()
}

fn put_link(l: &Link, now: i64) -> Result<(), String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO mail_send_cards (outbound_id, project_id, conversation_id, card_id, message_sha256, posted_at, closed_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL) \
         ON CONFLICT(outbound_id) DO UPDATE SET project_id = ?2, conversation_id = ?3, card_id = ?4, message_sha256 = ?5, posted_at = ?6, closed_at = NULL",
        rusqlite::params![l.outbound_id, l.project_id, l.conversation_id, l.card_id, l.message_sha256, now],
    )
    .map(|_| ())
    .map_err(|e| format!("mail_send_cards: {e}"))
}

fn mark_closed(outbound_id: &str, now: i64) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if let Err(e) = conn.execute("UPDATE mail_send_cards SET closed_at = ?2 WHERE outbound_id = ?1 AND closed_at IS NULL", rusqlite::params![outbound_id, now]) {
        k2_core::log_debug!("ERROR [mail-card] {outbound_id}: mark closed: {e}");
    }
}

/// At most this many email cards of one agent wait at once.
pub(crate) const MAX_OPEN_PER_AGENT: i64 = 20;

/// How many of `project_id`'s email cards are still open.
fn open_cards_of(project_id: &str) -> i64 {
    let Some(db) = k2_core::db::try_shared() else { return 0 };
    let conn = db.lock();
    conn.query_row("SELECT COUNT(*) FROM mail_send_cards WHERE project_id = ?1 AND closed_at IS NULL", rusqlite::params![project_id], |r| r.get(0)).unwrap_or(0)
}

/// The card waiting for `outbound_id`, if one does.
pub(crate) fn open_card(outbound_id: &str) -> Option<Link> {
    let l = link_of(outbound_id).filter(|l| l.closed_at.is_none())?;
    match overlay::get_thread_doc(&l.conversation_id, &l.card_id) {
        Ok(Some(d)) if d.is_pending_choice() && !d.is_due(overlay::now_secs()) => Some(l),
        _ => None,
    }
}

// ── the admin card for the same message (one at a time, ruling C) ────

/// The admin `mail.approve` requests still open for `outbound_id`.
fn admin_requests(workspace_id: &str, outbound_id: &str) -> Vec<k2_core::permission::request::PermissionRequest> {
    match crate::permission::store::open(Some(workspace_id)) {
        Ok(o) => o.into_iter().filter(|q| q.action == "mail.approve" && q.params.get("message").and_then(J::as_str) == Some(outbound_id)).collect(),
        Err(e) => {
            k2_core::log_debug!("ERROR [mail-card] open mail.approve requests of {workspace_id}: {e}");
            Vec::new()
        }
    }
}

/// Close the admin `mail.approve` cards still open for a message this card
/// decided (a decision on either card closes the other; the admin card's
/// own decision closes this one through [`on_decided`]).
fn close_admin_cards(row: &MailOutbound) {
    use k2_core::permission::request::RequestState;
    let (state, message) = match row.status.as_str() {
        "denied" if row.decided_by.as_deref() == Some("system:expired") => (RequestState::Expired, "Expired unanswered (7 days).".to_string()),
        "denied" => (RequestState::Denied, format!("Denied by {} (the email card or Approvals).", decider(row))),
        "pending" => return,
        _ => (RequestState::Approved, format!("Approved by {} (the email card or Approvals).", decider(row))),
    };
    let now = overlay::now_secs();
    for q in admin_requests(&row.owner_project_id, &row.id) {
        match crate::permission::store::cas_open_to(q.id.as_str(), state) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(e) => {
                k2_core::log_debug!("ERROR [mail-card] close {}: {e}", q.id);
                continue;
            }
        }
        let by = decider(row);
        let decided = crate::permission::store::Decided { state, by: Some(by.as_str()), via: Some("email-card"), reason: None, message: Some(message.as_str()), at: now };
        if let Err(e) = crate::permission::store::decide(q.id.as_str(), &decided) {
            k2_core::log_debug!("ERROR [mail-card] close {}: {e}", q.id);
        }
        if let (Some(c), Some(k)) = (q.conversation_id.as_deref(), q.card_id.as_deref()) {
            let close = if state == RequestState::Expired { crate::permission::present::CardClose::Expire } else { crate::permission::present::CardClose::Void };
            crate::permission::present::refresh_card(c, k, close);
        }
    }
}

// ── posting ─────────────────────────────────────────────────────────

/// May this held message get a card now? The tiers and the agent's general
/// cards on; an agent's own message (no notification, one-time link,
/// forward, or reply whose original the sender check didn't clear).
fn eligible(workspace_id: &str, msg: &OutboundMessage) -> bool {
    k2_core::permission::gate::tiers_on()
        && k2_core::permission::gate::general_enabled_for(workspace_id)
        && msg.notify.is_none()
        && !msg.ephemeral
        && msg.forward_of.is_none()
        && msg.source_check.is_none()
}

/// An agent's email was just held for approval: put its card up on the
/// agent's main Thread. Returns `{card, addr}` when one went up (or was
/// already waiting), else None (Settings alone decides it).
pub(crate) fn on_queued(outbound_id: &str) -> Option<J> {
    if !k2_core::permission::gate::tiers_on() {
        return None;
    }
    let store = DbOutboundStore::default();
    let row = store.load(outbound_id).ok().flatten()?;
    if row.status != "pending" {
        return None;
    }
    let msg = match store.load_message(outbound_id) {
        Ok(m) => m,
        Err(e) => {
            k2_core::log_debug!("ERROR [mail-card] {outbound_id}: read the message: {e}");
            return None;
        }
    };
    if !eligible(&row.owner_project_id, &msg) {
        return None;
    }
    if open_cards_of(&row.owner_project_id) >= MAX_OPEN_PER_AGENT {
        // Enough of this agent's email cards wait already: the rest are
        // decided in Settings (one agent can't fill its person's Thread).
        k2_core::log_debug!("[mail-card] {outbound_id}: {MAX_OPEN_PER_AGENT} email cards of this agent wait already; Settings only");
        return None;
    }
    if !admin_requests(&row.owner_project_id, outbound_id).is_empty() {
        // An admin card waits for it already: one approval card per message.
        return None;
    }
    post(&row, &msg, false)
}

fn post(row: &MailOutbound, msg: &OutboundMessage, replace: bool) -> Option<J> {
    let ws = row.owner_project_id.as_str();
    // The agent's main Thread, never a side chat's or an App room's own.
    let conversation_id = crate::overlay_routes::pinned_chat_of(ws)?;
    let handle = crate::permission::present::workspace_handle(ws);
    let sha = message_sha256(msg, row.send_after);
    let action = CardAction {
        id: ACTION.to_string(),
        // No hash here: every viewer gets the params, and the draft's hash
        // is the proof an Approve came from a view of the draft.
        params: json!({ "message": row.id, "subject": format!("your email {}", row.id) }),
        dedupe: row.id.clone(),
        result: None,
        view: None,
    };
    let general = json!({ "kind": KIND, "message": row.id });
    let expires_at = row.updated_at + send::APPROVAL_EXPIRE_SECS;
    let presented = crate::overlay_routes::present_general_action_card(
        &conversation_id,
        ws,
        &stub_prompt(&handle, msg),
        &[APPROVE, DENY],
        action,
        general,
        replace,
        expires_at,
    );
    match presented {
        Ok(crate::overlay_routes::Presented::Card { id, addr }) => {
            let link = Link {
                outbound_id: row.id.clone(),
                project_id: ws.to_string(),
                conversation_id,
                card_id: id.clone(),
                message_sha256: sha,
                closed_at: None,
            };
            if let Err(e) = put_link(&link, overlay::now_secs()) {
                k2_core::log_debug!("ERROR [mail-card] {}: {e}", row.id);
            }
            Some(json!({ "card": id, "addr": addr }))
        }
        Ok(crate::overlay_routes::Presented::Waiting { id }) => Some(json!({ "card": id, "addr": handle, "waiting": true })),
        Ok(crate::overlay_routes::Presented::NoThread) => None,
        Err(e) => {
            k2_core::log_debug!("ERROR [mail-card] {}: post the card: {e}", row.id);
            None
        }
    }
}

// ── answering ───────────────────────────────────────────────────────

/// The person gate (the Approvals route's floor): the owner token or an
/// Owner or Admin login whose name isn't reserved. `Err` is the hint.
pub(crate) fn require_admin(session_author: &str, verb: &str) -> Result<(), String> {
    if crate::session_author::is_owner_token(session_author) {
        return Ok(());
    }
    let ok = !k2_core::connect_users::is_reserved_username(session_author)
        && matches!(
            k2_core::connect_users::role_for_user(session_author),
            Some(k2_core::connect_users::Role::Owner | k2_core::connect_users::Role::Admin)
        );
    if ok {
        Ok(())
    } else {
        Err(format!("only this server's owner or an admin {verb} an email card (the same people as {SETTINGS})"))
    }
}

/// The person's tap: approve or deny through the Approvals routes' own
/// entries, as that person, while the message is exactly what the card
/// showed.
pub(crate) fn run_card(params: &J, answer: &str, by: &str) -> Result<J, String> {
    let id = params["message"].as_str().filter(|s| !s.is_empty()).ok_or("the card names no email")?;
    let sha = link_of(id).map(|l| l.message_sha256).ok_or("the card's message isn't on record")?;
    let store = DbOutboundStore::default();
    let row = store.load(id)?.ok_or_else(|| format!("no held email {id}"))?;
    if row.status != "pending" {
        return Err(format!("email {id} was already decided: {}", decision_of(&row)));
    }
    let msg = store.load_message(id)?;
    // Denying needs no match (refusing it is safe whatever it says now).
    if answer == APPROVE && message_sha256(&msg, row.send_after) != sha {
        // Never approve something else than the card showed: a card for the
        // message as it is now replaces this one.
        post(&row, &msg, true);
        return Err(format!("email {id} changed after this card was shown, so nothing was decided. A new card shows it as it is now."));
    }
    let who = if crate::session_author::is_owner_token(by) { crate::session_author::OWNER_TOKEN } else { by };
    // A draft too long for the card is approved where all of it is shown.
    if answer == APPROVE && too_long(&msg) {
        return Err(format!("email {id} is too long to show on the card, so it is approved in {SETTINGS} only (Deny works here)"));
    }
    let (resp, approve) = {
        let _deciding = Deciding::set(id);
        match answer {
            APPROVE => (crate::mail::routes_send::handle_approvals_approve(json!({ "id": id, "decidedBy": who }).to_string().as_bytes()), true),
            DENY => (
                crate::mail::routes_send::handle_approvals_deny(json!({ "id": id, "decidedBy": who, "note": "Denied on the email card." }).to_string().as_bytes()),
                false,
            ),
            other => return Err(format!("'{other}' isn't an answer to this card")),
        }
    };
    let v: J = serde_json::from_str(&resp.body).unwrap_or(J::Null);
    if !resp.status.starts_with("200") {
        // It may have left `pending` all the same (a failed send, the
        // 7-day auto-deny the route ran first): the card closes saying so.
        on_decided(id);
        let hint = v.pointer("/error/hint").and_then(J::as_str).or_else(|| v.get("message").and_then(J::as_str)).unwrap_or("the Approvals route refused");
        return Err(format!("email {id} wasn't {}: {hint}", if approve { "approved" } else { "denied" }));
    }
    let message = match (approve, v["status"].as_str()) {
        (false, _) => "Denied. The agent is told.".to_string(),
        (true, Some("scheduled")) => format!("Approved. It leaves after {}.", v["sendAfterRfc3339"].as_str().unwrap_or("its scheduled time")),
        (true, _) => "Approved. It is handed to the mail server now.".to_string(),
    };
    Ok(json!({ "message": message, "email": id, "approved": approve }))
}

/// The record's decision word for an answer on this card.
pub(crate) fn decision_word(answer: &str) -> Option<&'static str> {
    match answer {
        APPROVE => Some("approved"),
        DENY => Some("denied"),
        _ => None,
    }
}

/// The message was decided somewhere else while the card waited: the card
/// closes showing that ([`on_decided`]), and the tap is told.
pub(crate) fn decided_elsewhere(params: &J) -> Option<(String, overlay::PostAuthor, J)> {
    let id = params["message"].as_str()?;
    let row = DbOutboundStore::default().load(id).ok().flatten()?;
    if row.status == "pending" {
        return None;
    }
    on_decided(id);
    let label = if row.status == "denied" { DENY } else { APPROVE };
    let by = crate::overlay_routes::person_card_author(row.decided_by.as_deref().unwrap_or(crate::session_author::OWNER_TOKEN));
    Some((label.to_string(), by, json!({ "message": decision_of(&row) })))
}

/// After the card closed by its own answer or a dismiss: keep only the
/// header and the decision, close the admin card for the same message, and
/// mark the link. Returns the shrunk card for the frame.
pub(crate) fn after_card_closed(params: &J, conversation_id: &str, card_id: &str) -> Option<CardCallback> {
    let id = params["message"].as_str()?;
    let row = DbOutboundStore::default().load(id).ok().flatten()?;
    close_admin_cards(&row);
    mark_closed(id, overlay::now_secs());
    shrink(&row, conversation_id, card_id)
}

/// Rewrite a closed card to its header and the decision, and send the
/// frame. None when the card still waits or can't be read.
fn shrink(row: &MailOutbound, conversation_id: &str, card_id: &str) -> Option<CardCallback> {
    let store = DbOutboundStore::default();
    let msg = match store.load_message(&row.id) {
        Ok(m) => m,
        Err(e) => {
            k2_core::log_debug!("ERROR [mail-card] {}: read the message to shrink its card: {e}", row.id);
            return None;
        }
    };
    let handle = crate::permission::present::workspace_handle(&row.owner_project_id);
    let words = decided_stub(&handle, &msg, &decision_of(row));
    match overlay::shrink_closed_action_card(conversation_id, card_id, &words) {
        Ok(cb) => {
            crate::overlay_routes::publish_card_frame(&cb);
            Some(cb)
        }
        Err(e) => {
            k2_core::log_debug!("ERROR [mail-card] {}: shrink card {card_id}: {e}", row.id);
            None
        }
    }
}

/// A held message left `pending` (approved, scheduled, denied, auto-denied
/// after 7 days) by any other door (Settings, the CLI, an IT agent, the
/// admin card): its card closes showing the decision and keeps only its
/// header. The card's own answer is left to the answer route. (An admin
/// card is closed by this card's decision, [`after_card_closed`]; one
/// decided elsewhere goes stale at its click, as before.)
pub(crate) fn on_decided(outbound_id: &str) {
    if deciding(outbound_id) {
        return;
    }
    let Some(row) = DbOutboundStore::default().load(outbound_id).ok().flatten() else { return };
    if row.status == "pending" {
        return;
    }
    let Some(link) = link_of(outbound_id).filter(|l| l.closed_at.is_none()) else { return };
    let pending = matches!(overlay::get_thread_doc(&link.conversation_id, &link.card_id), Ok(Some(d)) if d.is_pending_choice());
    if pending {
        let expired = row.decided_by.as_deref() == Some("system:expired");
        let closed = if expired {
            overlay::void_card(&link.conversation_id, &link.project_id, &link.card_id, None).map(|_| ())
        } else {
            let label = if row.status == "denied" { DENY } else { APPROVE };
            let by = crate::overlay_routes::person_card_author(row.decided_by.as_deref().unwrap_or(crate::session_author::OWNER_TOKEN));
            crate::overlay_routes::close_action_card_as(&link.conversation_id, &link.card_id, label, by, json!({ "message": decision_of(&row) })).map_err(String::from)
        };
        if let Err(e) = closed {
            k2_core::log_debug!("ERROR [mail-card] {outbound_id}: close card {}: {e}", link.card_id);
        }
    }
    mark_closed(outbound_id, overlay::now_secs());
    shrink(&row, &link.conversation_id, &link.card_id);
}

/// A push about this card names no part of the message.
pub(crate) fn push_preview(doc: &OverlayDoc) -> Option<String> {
    doc.choice.as_ref().filter(|c| is_ours(c)).map(|_| PUSH_LINE.to_string())
}

/// Is this a pending email card (the general switch-off closes it)?
pub(crate) fn is_ours(c: &k2_core::overlay::ChoiceBody) -> bool {
    c.action.as_ref().is_some_and(|a| a.id == ACTION)
}

#[cfg(test)]
#[path = "send_card_tests.rs"]
mod tests;
