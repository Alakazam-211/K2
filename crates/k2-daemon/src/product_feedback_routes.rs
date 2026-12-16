//! `/cli/product-feedback/*` — Send feedback to K2
//! (prd-k2-product-feedback-v1 rev 3 PF17, 0.46.11). Not the tickets
//! (`/cli/feedback/*`, whose POST prefix arm would catch a route under it).
//!
//! Routes (every mutating one POST-only: a GET is 405):
//! - `POST diagnostics` `{client?, page?, k2Version?, cliVersion?,
//!   includeClientFaults?}` → `{draftId, sections: [{id, title, text,
//!   bytes}], bytes, expiresAt}`: collects and scrubs the K2 details for
//!   the preview (PF26), kept an hour. An agent only while the owner
//!   turned on `agentDiagnostics` (PF10a).
//! - `POST send` `{category?, text, contactEmail?, client?, k2Version?,
//!   locale?, diagnostics?: {draftId, drop?, edited?}, screenshot?:
//!   {draftId, sha256}}` → `{id, state}`
//! - `POST screenshot` `{image, source, capture?}` → `{draftId, sha256,
//!   bytes, width, height, source, capture, expiresAt}`: a person's
//!   flattened PNG (base64, or a `data:image/png;base64,` URL; at most
//!   2 MiB, a 3 MiB body), checked, chunks cut, kept an hour as a draft
//!   (prd-feedback-screenshot-v1 §5.2). `GET screenshot?draftId=` → the
//!   stored bytes as `{dataUrl, sha256, bytes, width, height, source,
//!   capture}` (the picture the person confirms); `?id=pf_…` → a row's
//!   picture while it is still on the box. `POST screenshot/forget
//!   {draftId}` (Remove). People only: every passport gets 403
//!   `screenshot_people_only`, on these routes and on a `send` that names
//!   a screenshot. `send` refuses a hash that isn't the draft's (409
//!   `screenshot_changed`): what is sent is what the person saw.
//! - `GET  list?state=&limit=` → own rows; the owner and admins see all.
//!   Each row says its makers' news (0.46.20): `status`, `statusVersion`,
//!   `statusLine`, `duplicateOf`, `closed`, `replyCount`, `unreadReplies`,
//!   `canReply`. Asks the intake for news at the loop's next tick unless it
//!   asked in the last 10 minutes.
//! - `GET  show?id=` → one row (own; the owner and admins any), with
//!   `ticketId` and `news`: the makers' messages and statuses and this
//!   server's answers, oldest first (`[{kind: reply|status|answer, id, at,
//!   author, text, status, version, duplicateOf, unread, state, error}]`).
//!   Asks for news like list.
//! - `POST retry {id}` (`failed` → `queued`), `POST cancel {id}`
//!   (`queued` → `cancelled`)
//! - `POST reply {id, text}` → `{messageId, state}`: answer the makers
//!   about a sent report (docs/product-feedback-replies-v1.md §3). Its
//!   sender or the owner only; not a closed report (409 `ticket_closed`:
//!   send new feedback that follows it); text 1 to 4000 bytes, vault values
//!   replaced; an agent within the same limits as sending (an answer is a
//!   send). Queued and sent at once by the answers drain.
//! - `GET  replies?unread=&open=` → `{tickets: [{ticketId, clientId,
//!   status, statusVersion, statusLine, duplicateOf, closed, canReply,
//!   unread, feedback, replies: [{replyId, kind, createdAt, author, text,
//!   status, version, duplicateOf, unread}], answers: [{messageId,
//!   createdAt, text, state, error}]}], unread, fetch}`: the makers' news,
//!   only what the caller may read: the report's sender (the outbox's
//!   record of who sent it) and the server's owner (the owner token or an
//!   Owner login; an Admin reads only their own). `unread=1` only the
//!   unread ones; `open=1` asks for news like list.
//! - `POST replies/read {replyIds?: [...], all?: true}` → `{marked,
//!   unread}`: read marks for the caller's side (sender, owner, or both);
//!   a reply it can't read is never touched.
//! - `send`'s `follows: "<ticketId>"` ("Still happening"): a ticket of a
//!   report the caller may read, else 400 `bad_follows`.
//! - `GET  settings` → `{enabled, agents, agentPlatform, agentAttach,
//!   agentDiagnostics, agentsAsked, agentsAskedAt, agentsAskedBy,
//!   agentScopes, attachParts: [{id, label}], rememberDiagnostics, canEdit,
//!   canSend, why?, message?, endpoint, contactAddress, pending, service}`;
//!   `POST settings` `{enabled?, agents?, agentPlatform?, agentAttach?,
//!   agentDiagnostics?}` (the owner or an admin, a person) and
//!   `{rememberDiagnostics?}` (any person, for themselves). Each server
//!   key a write changes is one `product-feedback-settings` row in the
//!   auth audit (who, the key, old to new).
//!
//! **Agents report problems on their own (0.46.17, opt-in).** `agents`
//! lets agents report CLI problems, `agentPlatform` anything else about
//! the platform, `agentAttach` lists the parts of the details they may attach
//! (`attachParts`; `"none"` or `[]` is none, `"all"` every part). Any of
//! the three in a write is the person's answer: the daemon stamps
//! `agentsAskedAt` and `agentsAskedBy`; one write sets all three.
//! `agentDiagnostics` (0.46.11) still works: `true` is every part, `false`
//! none. While nobody has answered, the parts alone are refused (409
//! `answer_agents_first`): the answer names `agents` (or `agentPlatform`). **A settings file without `agentsAskedAt` (every server before
//! 0.46.17, and a new install) is all off for agents** until a person
//! answers; see `k2_core::product_feedback::settings`.
//!
//! An agent's `send` says its `scope`: `cli` (with `command`, the command
//! it ran) or `platform` (missing = `platform`, the stricter one, for an
//! older CLI). Neither switch on: 403 `agents_off`; `platform` while only
//! `agents` is on: 403 `scope_off`. Its attached details are only the parts
//! allowed (the versions always). The scope and the command go out as the
//! report's first details section, `agent-report` (the intake takes no
//! other new field), so the service sees every agent report tagged by
//! scope and the Sent tab shows it as sent. A person's report has no scope.
//!
//! Who: the owner token, a Connect login (Member floor in `route_policy`),
//! a K2 terminal's passport (a person typing) and an agent's passport. App
//! passes and API keys: 403 `product_feedback_wrong_credential`. An agent
//! sends only while a person allowed it (above), within the box limits (1 a
//! minute and 3 a day per workspace, 10 a day for all agents), with no
//! contact email. Only `senderKind` leaves the box; the sender's name stays
//! here.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{json, Value as J};

use k2_core::connect_users::Role;
use k2_core::{cli_name, product_name};
use k2_core::product_feedback::replies;
use k2_core::product_feedback::store::{self, Row, State};
use k2_core::product_feedback::{self as pf, now_ms, settings};

use crate::cli_response::CliResponse;
use crate::caller_who::Who;
use crate::product_feedback_drain as drain;
use crate::session_events::{emit, SessionEvent};
use k2_core::brand::PRODUCT_NAME;

/// A send carries the edited diagnostics (≤ 256 KB of text, escaped).
pub const MAX_BODY: usize = 1024 * 1024;
/// The screenshot upload: a 2 MiB PNG as base64 (about 2.67 MiB) in JSON.
pub const MAX_SCREENSHOT_BODY: usize = 3 * 1024 * 1024;

pub const DIAGNOSTICS: &str = "/cli/product-feedback/diagnostics";
pub const SEND: &str = "/cli/product-feedback/send";
pub const LIST: &str = "/cli/product-feedback/list";
pub const SHOW: &str = "/cli/product-feedback/show";
pub const RETRY: &str = "/cli/product-feedback/retry";
pub const CANCEL: &str = "/cli/product-feedback/cancel";
pub const SETTINGS: &str = "/cli/product-feedback/settings";
pub const SCREENSHOT: &str = "/cli/product-feedback/screenshot";
pub const SCREENSHOT_FORGET: &str = "/cli/product-feedback/screenshot/forget";
pub const REPLIES: &str = "/cli/product-feedback/replies";
pub const REPLIES_READ: &str = "/cli/product-feedback/replies/read";
pub const REPLY: &str = "/cli/product-feedback/reply";

pub const GET_ROUTES: &[&str] = &[LIST, SHOW, SETTINGS, SCREENSHOT, REPLIES];
pub const POST_ROUTES: &[&str] = &[DIAGNOSTICS, SEND, RETRY, CANCEL, SETTINGS, SCREENSHOT, SCREENSHOT_FORGET, REPLIES_READ, REPLY];

pub fn is_route(path: &str) -> bool {
    GET_ROUTES.contains(&path) || POST_ROUTES.contains(&path)
}

/// The body cap for `path`: [`MAX_SCREENSHOT_BODY`] for the screenshot
/// upload, [`MAX_BODY`] for every other route here. The dispatcher and the
/// cell server both read it.
pub fn max_body(path: &str) -> usize {
    if path == SCREENSHOT {
        MAX_SCREENSHOT_BODY
    } else {
        MAX_BODY
    }
}

/// POST-only rows (a GET on them is 405).
pub fn is_post_only(path: &str) -> bool {
    POST_ROUTES.contains(&path) && !GET_ROUTES.contains(&path)
}

pub fn who_from_tcp(query: &str, bearer: Option<&str>, owner_token: &str) -> Who {
    crate::caller_who::who_from_tcp(query, bearer, owner_token)
}

fn resp(status: &'static str, body: J) -> CliResponse {
    CliResponse { status, content_type: "application/json", body: body.to_string() }
}

fn ok(mut body: J) -> CliResponse {
    if let Some(o) = body.as_object_mut() {
        o.insert("ok".into(), json!(true));
    }
    resp("200 OK", body)
}

fn refuse(status: &'static str, code: &str, message: impl Into<String>) -> CliResponse {
    resp(status, json!({ "ok": false, "error": code, "message": message.into() }))
}

/// The refusal for a body over [`max_body`].
pub fn too_large(path: &str) -> CliResponse {
    if path == SCREENSHOT {
        return refuse(
            "413 Payload Too Large",
            "screenshot_too_large",
            "A screenshot is at most 2 MB. Attach a smaller image.",
        );
    }
    refuse("413 Payload Too Large", "body_too_large", format!("Bodies here are at most {} KiB.", MAX_BODY / 1024))
}

fn bad(code: &str, message: impl Into<String>) -> CliResponse {
    refuse("400 Bad Request", code, message)
}

fn db_err(e: impl std::fmt::Display) -> CliResponse {
    CliResponse::internal_error(format!("product feedback store: {e}"))
}

/// The caller, as this module sees it.
#[derive(Debug, Clone)]
pub(crate) struct Caller {
    /// `person` or `agent` (what leaves the box).
    kind: &'static str,
    /// Local only: `owner`, `login:<user>`, `agent:<pid>`, `shell:<pid>`.
    sender: String,
    /// A person's own key for the remembered choice (owner token: `owner`).
    username: Option<String>,
    /// Owner token or an Owner/Admin login.
    admin: bool,
    /// The box's owner: the owner token or an Owner login (never an
    /// Admin). Reads every reply (contract-feedback-replies-v1 §4).
    owner: bool,
    /// A passport (agent or K2 terminal): always `client: cli`.
    passport: bool,
}

impl Caller {
    fn is_agent(&self) -> bool {
        self.kind == "agent"
    }

    /// The caller as the reply rule sees it.
    fn viewer(&self) -> replies::Viewer<'_> {
        replies::Viewer { sender: &self.sender, owner: self.owner }
    }
}

pub(crate) fn caller(who: &Who) -> Result<Caller, CliResponse> {
    Ok(match who {
        Who::Owner => {
            Caller { kind: "person", sender: "owner".into(), username: Some("owner".into()), admin: true, owner: true, passport: false }
        }
        Who::Login { username, role } => Caller {
            kind: "person",
            sender: format!("login:{username}"),
            username: Some(username.clone()),
            admin: *role >= Role::Admin,
            owner: *role == Role::Owner,
            passport: false,
        },
        // A K2 terminal tab: a person typing (PF9: only an agent passport
        // is an agent).
        Who::Shell { project_id, .. } => {
            Caller { kind: "person", sender: format!("shell:{project_id}"), username: None, admin: false, owner: false, passport: true }
        }
        Who::Agent { project_id, .. } => {
            Caller { kind: "agent", sender: format!("agent:{project_id}"), username: None, admin: false, owner: false, passport: true }
        }
        Who::Wrong => {
            return Err(refuse(
                "403 Forbidden",
                "product_feedback_wrong_credential",
                concat!("App passes and API keys can't send feedback to ", product_name!(), ". People use the button next to Help; agents use ", cli_name!(), " send-feedback."),
            ))
        }
        Who::Invalid => return Err(refuse("401 Unauthorized", "unauthorized", "Sign in to this server first.")),
    })
}

/// Whether `c` may see `row`.
fn visible(c: &Caller, row: &Row) -> bool {
    c.admin || row.sender == c.sender
}

fn project_name(id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT name FROM projects WHERE id = ?1", [id], |r| r.get::<_, String>(0)).ok()
}

/// How the Sent tab names the sender (local only).
fn sender_label(sender: &str) -> String {
    if sender == "owner" {
        return "the owner".into();
    }
    if let Some(u) = sender.strip_prefix("login:") {
        return u.to_string();
    }
    if let Some(p) = sender.strip_prefix("agent:") {
        return format!("agent in {}", project_name(p).unwrap_or_else(|| "a removed workspace".into()));
    }
    if let Some(p) = sender.strip_prefix("shell:") {
        return format!("{PRODUCT_NAME} terminal in {}", project_name(p).unwrap_or_else(|| "a removed workspace".into()));
    }
    sender.to_string()
}

/// `code: detail` → (code, detail).
fn split_error(e: &str) -> (String, String) {
    match e.split_once(": ") {
        Some((c, d)) if c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') => (c.to_string(), d.to_string()),
        _ => (String::new(), e.to_string()),
    }
}

/// The plain line the Sent tab and the CLI show for a row's reason.
pub fn reason_line(code: &str, detail: &str) -> String {
    match code {
        k2_core::product_feedback::wire::E_UNREACHABLE | k2_core::product_feedback::wire::E_RELAY_NOT_READY => {
            concat!(product_name!(), "'s feedback service isn't reachable yet. Your feedback is saved on this server and sends when it is.").into()
        }
        "" => detail.to_string(),
        _ => detail.to_string(),
    }
}

/// `full` rows (show) say whether the picture is still on the box.
fn row_json(c: &Caller, r: &Row, full: bool, shot_on_box: bool) -> J {
    let (code, detail) = r.last_error.as_deref().map(split_error).unwrap_or_default();
    let mut v = json!({
        "id": r.id,
        "createdAt": r.created_at,
        "updatedAt": r.updated_at,
        "category": r.category,
        "text": r.body,
        "senderKind": r.sender_kind,
        "client": r.client,
        "sender": sender_label(&r.sender),
        "mine": r.sender == c.sender,
        "state": r.state.as_str(),
        "attempts": r.attempts,
        "nextAttemptAt": if r.state == State::Queued { json!(r.next_attempt_at) } else { J::Null },
        "error": if code.is_empty() { J::Null } else { json!(code) },
        "errorMessage": r.last_error.as_ref().map(|_| reason_line(&code, &detail)),
        "remoteId": r.remote_id,
        "sentAt": r.sent_at,
        "contactEmail": r.contact_email,
        "hasDiagnostics": r.diagnostics_json.is_some(),
        "hasScreenshot": r.screenshot_meta.is_some(),
        // An agent report's scope (0.46.17); null for a person's or an
        // older agent row.
        "scope": serde_json::from_str::<J>(&r.meta_json).ok().and_then(|m| m.get("scope").cloned()).unwrap_or(J::Null),
    });
    if full {
        v["screenshot"] = match r.screenshot_meta.as_deref().and_then(pf::screenshot::Meta::parse) {
            Some(m) => json!({
                "bytes": m.bytes,
                "width": m.width,
                "height": m.height,
                "source": m.source,
                "capture": m.capture,
                "onBox": shot_on_box,
            }),
            None => J::Null,
        };
        let sections: J = r
            .diagnostics_json
            .as_deref()
            .and_then(|d| serde_json::from_str(d).ok())
            .unwrap_or(J::Null);
        v["diagnostics"] = sections;
        v["meta"] = serde_json::from_str(&r.meta_json).unwrap_or(J::Null);
    }
    if let Err(e) = add_news(c, r, full, &mut v) {
        k2_core::log_debug!("[product-feedback] news for {}: {e}", r.id);
    }
    v
}

/// A row's news from the makers (0.46.20): its status (anyone who may see
/// the row), and the counts of the messages the caller may read (the
/// sender and the owner). `full` (show): the whole timeline, `news`, with
/// this server's answers.
fn add_news(c: &Caller, r: &Row, full: bool, v: &mut J) -> rusqlite::Result<()> {
    let viewer = c.viewer();
    let reads = replies::roles(&viewer, &r.sender).visible();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let status = replies::status_of(&conn, &r.id)?;
    let events = if reads { replies::for_report(&conn, &r.id)? } else { Vec::new() };
    let mine = if reads && full { replies::answers::for_report(&conn, &r.id)? } else { Vec::new() };
    drop(conn);
    let messages = events.iter().filter(|e| e.is_message()).count();
    let unread = events.iter().filter(|e| e.is_message() && replies::unread_for(&viewer, e)).count();
    let closed = status.as_ref().is_some_and(replies::Status::closed);
    v["status"] = json!(status.as_ref().map(|s| s.status.as_str()));
    v["statusVersion"] = json!(status.as_ref().and_then(|s| s.version.as_deref()));
    v["statusLine"] = json!(status.as_ref().map(replies::Status::line));
    v["duplicateOf"] = json!(status.as_ref().and_then(|s| s.duplicate_of.as_deref()));
    v["closed"] = json!(closed);
    v["replyCount"] = json!(messages);
    v["unreadReplies"] = json!(unread);
    v["canReply"] = json!(reads && r.state == State::Sent && r.remote_id.is_some() && !closed);
    if full {
        v["ticketId"] = json!(r.remote_id);
        let mut news: Vec<(i64, J)> = events
            .iter()
            .map(|e| {
                (
                    e.created_at,
                    json!({
                        "kind": e.kind,
                        "id": e.reply_id,
                        "at": e.created_at,
                        "author": if e.is_message() { json!(e.author) } else { J::Null },
                        "text": if e.is_message() { json!(e.body) } else { J::Null },
                        "status": e.status,
                        "statusLine": replies::status_line(&e.status, e.version.as_deref()),
                        "version": e.version,
                        "duplicateOf": e.duplicate_of,
                        "unread": replies::unread_for(&viewer, e),
                    }),
                )
            })
            .collect();
        news.extend(mine.iter().map(|a| (a.created_at, answer_json(a))));
        news.sort_by_key(|(at, _)| *at);
        v["news"] = J::Array(news.into_iter().map(|(_, j)| j).collect());
    }
    Ok(())
}

/// One answer of this server's, as `show` and `replies` give it.
fn answer_json(a: &replies::answers::Answer) -> J {
    let (code, detail) = a.last_error.as_deref().map(split_error).unwrap_or_default();
    json!({
        "kind": "answer",
        "id": a.id,
        "messageId": a.id,
        "at": a.created_at,
        "createdAt": a.created_at,
        "author": sender_label(&a.sender),
        "text": a.body,
        "state": a.state.as_str(),
        "error": if code.is_empty() { J::Null } else { json!(code) },
        "errorMessage": a.last_error.as_ref().map(|_| reason_line(&code, &detail)),
    })
}

fn emit_row(id: &str, st: State, error: Option<&str>) {
    let _ = emit(SessionEvent::ProductFeedbackStatus {
        id: id.to_string(),
        state: st.as_str().to_string(),
        error: error.map(str::to_string),
    });
}

/// [`service_json`] for the settings answer: a hold the drain last saw
/// has no message of its own there (`why` and `message` already say it;
/// clients printed the same sentence twice).
fn settings_service() -> J {
    let mut v = service_json();
    if v["state"] == "held" {
        v["message"] = J::Null;
    }
    v
}

fn service_json() -> J {
    match drain::service_seen() {
        None => json!({ "state": "unknown" }),
        Some(s) => {
            let message = match s.state {
                "ok" => concat!(product_name!(), "'s feedback service is reachable.").to_string(),
                "unreachable" => reason_line(k2_core::product_feedback::wire::E_UNREACHABLE, ""),
                "paused" => "Alakazam paused the feedback service for now. Your feedback is saved and sends when it opens.".into(),
                "limited" => "The feedback service asked this server to wait. Your feedback is saved and sends later.".into(),
                _ => s.detail.clone().unwrap_or_default(),
            };
            json!({ "state": s.state, "code": s.code, "message": message, "at": s.at_ms })
        }
    }
}

pub fn handle(path: &str, is_post: bool, who: Who, body: &[u8], params: &HashMap<String, String>) -> CliResponse {
    let c = match caller(&who) {
        Ok(c) => c,
        Err(r) => return r,
    };
    match (path, is_post) {
        (DIAGNOSTICS, true) => diagnostics(&c, body),
        (SEND, true) => send(&c, body),
        (LIST, false) => list(&c, params),
        (SHOW, false) => show(&c, params),
        (RETRY, true) => transition(&c, body, true),
        (CANCEL, true) => transition(&c, body, false),
        (SETTINGS, false) => settings_get(&c),
        (SETTINGS, true) => settings_post(&c, body),
        (SCREENSHOT, true) => screenshot_put(&c, body),
        (SCREENSHOT, false) => screenshot_get(&c, params),
        (SCREENSHOT_FORGET, true) => screenshot_forget(&c, body),
        (REPLIES, false) => replies_get(&c, params),
        (REPLIES_READ, true) => replies_read(&c, body),
        (REPLY, true) => reply(&c, body),
        _ => CliResponse::method_not_allowed(),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendBody {
    category: Option<String>,
    text: Option<String>,
    contact_email: Option<String>,
    client: Option<String>,
    k2_version: Option<String>,
    locale: Option<String>,
    diagnostics: Option<DiagChoice>,
    screenshot: Option<ShotChoice>,
    /// An agent's: `cli` or `platform` (missing = `platform`).
    scope: Option<String>,
    /// An agent's `cli` report: the command it ran.
    command: Option<String>,
    /// "Still happening": the ticket this one follows (one the caller got
    /// a reply on).
    follows: Option<String>,
}

/// The longest `command` an agent report carries, in bytes.
pub const MAX_COMMAND_BYTES: usize = 1000;

/// The details section every agent report carries first: its scope and,
/// for `cli`, the command.
pub const AGENT_REPORT_SECTION: &str = "agent-report";

/// Room kept in an agent's details for [`AGENT_REPORT_SECTION`].
const AGENT_REPORT_ROOM: usize = 2048;

/// The screenshot the person confirmed: the draft, and the hash of the
/// bytes they saw.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShotChoice {
    draft_id: Option<String>,
    sha256: Option<String>,
}

/// Which preview to send and what the person left out (PF26).
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiagChoice {
    draft_id: Option<String>,
    #[serde(default)]
    drop: Vec<String>,
    #[serde(default)]
    edited: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiagBody {
    client: Option<String>,
    page: Option<String>,
    k2_version: Option<String>,
    cli_version: Option<String>,
    #[serde(default)]
    include_client_faults: bool,
}

fn need_owner() -> CliResponse {
    refuse(
        "403 Forbidden",
        "diagnostics_need_owner",
        concat!("An agent can't consent for a person. No part of the ", product_name!(), " details is allowed for agents on this server; send it again without them, or ask your owner which parts agents may attach (", cli_name!(), " setup agent-reports --attach)."),
    )
}

/// An agent's share of a details bundle: the versions (always) and the
/// parts the person allowed, in the bundle's order. Everything else
/// ("Where you were" among them) is left out.
fn agent_parts(sections: Vec<pf::diagnostics::Section>, allowed: &[String]) -> Vec<pf::diagnostics::Section> {
    sections
        .into_iter()
        .filter(|s| s.id == settings::ALWAYS_PART || allowed.iter().any(|a| *a == s.id))
        .collect()
}

/// `client` for this caller: a passport is always `cli`.
fn client_of<'a>(c: &Caller, asked: Option<&'a str>) -> Result<&'a str, CliResponse> {
    if c.passport {
        return Ok("cli");
    }
    match asked.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("cli") {
        x if pf::CLIENTS.contains(&x) => Ok(x),
        _ => Err(bad("bad_client", "client is one of desktop, web, cli.")),
    }
}

fn diagnostics(c: &Caller, body: &[u8]) -> CliResponse {
    let b: DiagBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    // An agent: only the parts the person allowed (none = refused).
    let agent_allowed = if c.is_agent() {
        let policy = settings::load().agent_policy();
        if !policy.cli {
            return agents_off();
        }
        if policy.attach.is_empty() {
            return need_owner();
        }
        Some(policy.attach)
    } else {
        None
    };
    let client = match client_of(c, b.client.as_deref()) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let ctx = crate::product_feedback_diag::Context {
        client: client.to_string(),
        page: b.page,
        desktop_version: b.k2_version.as_deref().and_then(|v| pf::short_field(v, 32)),
        cli_version: b.cli_version.as_deref().and_then(|v| pf::short_field(v, 32)),
        include_client_faults: b.include_client_faults && !c.passport,
    };
    let now = now_ms();
    let (facts, logs, book) = crate::product_feedback_diag::gather(&ctx);
    let sections = pf::diagnostics::build(&facts, &logs, &book, now);
    let sections = match &agent_allowed {
        // Room for the agent-report section the send puts first.
        Some(allowed) => pf::diagnostics::fit(agent_parts(sections, allowed), pf::MAX_DIAGNOSTICS_BYTES - AGENT_REPORT_ROOM),
        None => sections,
    };
    let draft = pf::diagnostics::put_draft(&c.sender, sections, now);
    let list: Vec<J> = draft
        .sections
        .iter()
        .map(|s| json!({ "id": s.id, "title": s.title, "text": s.text, "bytes": s.text.len() }))
        .collect();
    ok(json!({
        "draftId": draft.id,
        "sections": list,
        "bytes": pf::diagnostics::bytes_of(&draft.sections),
        "expiresAt": draft.created_at + pf::diagnostics::DRAFT_TTL_MS,
    }))
}

fn parse<T: for<'de> Deserialize<'de> + Default>(body: &[u8]) -> Result<T, CliResponse> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(T::default());
    }
    serde_json::from_slice(body).map_err(|e| bad("bad_json", format!("The body isn't the JSON this route takes: {e}")))
}

/// Neither agent switch is on (or no person answered yet).
fn agents_off() -> CliResponse {
    refuse(
        "403 Forbidden",
        "agents_off",
        concat!("Agents don't report ", product_name!(), " problems on this server: a person hasn't allowed it. Don't send it; your person turns it on with ", cli_name!(), " setup agent-reports (or tell them and they send it)."),
    )
}

/// A `platform` report while only CLI problems are allowed.
fn scope_off() -> CliResponse {
    refuse(
        "403 Forbidden",
        "scope_off",
        concat!("On this server agents report only ", product_name!(), " CLI problems (--scope cli, with the command you ran). Anything else about ", product_name!(), " needs your person to allow it (", cli_name!(), " setup agent-reports --agents all)."),
    )
}

/// Why `c` may not send now (PF7, PF8, PF14, PF19, and the agent opt-in:
/// no agent switch on), as the refusal. The scope is checked after.
///
/// `saves_while_held`: a new report (0.47.6) is saved under a hold that
/// [`drain::Hold::saves_new_reports`] (no Connect pairing): it waits as
/// `queued` and goes once the server is paired. An answer to a report
/// passes `false` and is refused as before.
fn send_gate(c: &Caller, policy: &settings::AgentPolicy, saves_while_held: bool) -> Option<CliResponse> {
    if let Some(h) = drain::hold() {
        if !(saves_while_held && h.saves_new_reports()) {
            let status = if h == drain::Hold::NeedsConnect { "409 Conflict" } else { "403 Forbidden" };
            return Some(refuse(status, h.code(), h.refusal_message()));
        }
    }
    if c.is_agent() && !policy.cli {
        return Some(agents_off());
    }
    None
}

/// An agent's scope and command, checked: `(scope, command)`. A missing
/// scope is `platform` (an older CLI sends none); `cli` needs the command.
fn agent_scope(b: &SendBody) -> Result<(&'static str, Option<String>), CliResponse> {
    let scope = match b.scope.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => settings::SCOPE_PLATFORM,
        Some(s) => match settings::SCOPES.iter().find(|x| **x == s) {
            Some(x) => x,
            None => return Err(bad("bad_scope", concat!("scope is cli (a ", product_name!(), " CLI problem) or platform (anything else about ", product_name!(), ")."))),
        },
    };
    let command = b.command.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let command = match command {
        None if scope == settings::SCOPE_CLI => {
            return Err(bad("command_required", concat!("A cli report names the command you ran: command (", cli_name!(), " send-feedback --scope cli --command \"", cli_name!(), " …\").")))
        }
        None => None,
        Some(cmd) if cmd.len() > MAX_COMMAND_BYTES || cmd.chars().any(|ch| ch.is_control()) => {
            return Err(bad("bad_command", format!("command is the one line you ran, at most {MAX_COMMAND_BYTES} bytes.")))
        }
        Some(cmd) => Some(k2_core::redaction::redact(cmd)),
    };
    Ok((scope, command))
}

/// The [`AGENT_REPORT_SECTION`] text.
fn agent_report_text(scope: &str, command: Option<&str>) -> String {
    let what = if scope == settings::SCOPE_CLI { concat!("a ", product_name!(), " CLI problem") } else { concat!("something about ", product_name!()) };
    match command {
        Some(cmd) => format!("Scope: {scope} ({what})\nCommand: {cmd}"),
        None => format!("Scope: {scope} ({what})"),
    }
}

/// The row's stored versions, and for an agent its scope and command
/// (local: the Sent tab and `show` read them; the intake gets them as the
/// [`AGENT_REPORT_SECTION`] only).
fn meta(c: &Caller, client: &str, b: &SendBody, agent: Option<&(&'static str, Option<String>)>) -> J {
    let daemon = env!("CARGO_PKG_VERSION");
    let k2 = if client == "desktop" && !c.passport {
        b.k2_version.as_deref().and_then(|v| pf::short_field(v, 32)).unwrap_or_else(|| daemon.to_string())
    } else {
        daemon.to_string()
    };
    let locale = b
        .locale
        .as_deref()
        .and_then(|l| pf::short_field(l, 35))
        .or_else(|| {
            std::env::var("LANG").ok().and_then(|l| pf::short_field(l.split('.').next().unwrap_or(""), 35))
        })
        .unwrap_or_default();
    let mut m = json!({
        "k2Version": k2,
        "daemonVersion": daemon,
        "installKind": crate::boot_status::install_kind(),
        "os": std::env::consts::OS,
        "osVersion": pf::os_version(),
        "arch": std::env::consts::ARCH,
        "locale": locale,
    });
    if let Some((scope, command)) = agent {
        m["scope"] = json!(scope);
        if let Some(cmd) = command {
            m["command"] = json!(cmd);
        }
    }
    m
}

fn send(c: &Caller, body: &[u8]) -> CliResponse {
    let b: SendBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if b.screenshot.is_some() && c.passport {
        return people_only();
    }
    let policy = settings::load().agent_policy();
    if let Some(r) = send_gate(c, &policy, true) {
        return r;
    }
    // An agent's scope (a person's report has none; one sent is ignored).
    let agent = if c.is_agent() {
        match agent_scope(&b) {
            Ok((scope, _)) if !policy.allows(scope) => return scope_off(),
            Ok(x) => Some(x),
            Err(r) => return r,
        }
    } else {
        None
    };
    let category = b.category.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("other");
    if !pf::CATEGORIES.contains(&category) {
        return bad("bad_category", "category is one of bug, idea, praise, other.");
    }
    let client = match client_of(c, b.client.as_deref()) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let text = match pf::clean_text(b.text.as_deref().unwrap_or("")) {
        Ok(t) => t,
        Err((code, msg)) => return bad(code, msg),
    };
    let contact = match b.contact_email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(_) if c.is_agent() => {
            return bad("contact_people_only", "Only a person can ask Alakazam to email them; leave contactEmail out.")
        }
        Some(e) if pf::valid_email(e) => Some(e.to_string()),
        Some(_) => return bad("bad_email", "contactEmail is one email address."),
    };
    // The preview's own bytes, minus what the person left out (PF26): the
    // daemon never collects again here.
    let mut draft_id: Option<String> = None;
    let diagnostics: Vec<pf::diagnostics::Section> = match &b.diagnostics {
        None => Vec::new(),
        Some(choice) => {
            if c.is_agent() && policy.attach.is_empty() {
                return need_owner();
            }
            let id = choice.draft_id.as_deref().unwrap_or("").trim();
            let Some(draft) = pf::diagnostics::get_draft(id, &c.sender, now_ms()) else {
                return refuse(
                    "410 Gone",
                    "draft_expired",
                    concat!("That preview of the ", product_name!(), " details is gone (they are kept an hour). Open the preview again."),
                );
            };
            match pf::diagnostics::choose(&draft.sections, &choice.drop, &choice.edited) {
                Ok(sections) => {
                    // An agent's: only the parts allowed now (the person
                    // may have narrowed them since the preview).
                    let sections = if c.is_agent() { agent_parts(sections, &policy.attach) } else { sections };
                    draft_id = Some(draft.id.clone());
                    sections
                }
                Err(e) => return bad("diagnostics_edit", e),
            }
        }
    };
    // Every agent report's first section: its scope (and command), the
    // service's tag.
    let diagnostics = match &agent {
        Some((scope, command)) => {
            let mut all = vec![pf::diagnostics::Section {
                id: AGENT_REPORT_SECTION.into(),
                title: "Agent report".into(),
                text: agent_report_text(scope, command.as_deref()),
            }];
            all.extend(diagnostics);
            pf::diagnostics::fit(all, pf::MAX_DIAGNOSTICS_BYTES)
        }
        None => diagnostics,
    };
    let diagnostics_json = (!diagnostics.is_empty()).then(|| serde_json::to_string(&diagnostics).expect("sections serialize"));
    // The picture the person saw (§3.1 D): the draft's own bytes, only
    // when the hash they confirmed is the draft's.
    let shot = match &b.screenshot {
        None => None,
        Some(choice) => {
            let id = choice.draft_id.as_deref().unwrap_or("").trim();
            let Some(draft) = pf::screenshot::get_draft(id, &c.sender, now_ms()) else {
                return refuse(
                    "410 Gone",
                    "screenshot_expired",
                    "That screenshot is gone from the server (it's kept an hour). Add it again.",
                );
            };
            let seen = choice.sha256.as_deref().unwrap_or("").trim().to_ascii_lowercase();
            if seen != draft.sha256 {
                return refuse(
                    "409 Conflict",
                    "screenshot_changed",
                    "The picture changed after you saw it. Look at it again.",
                );
            }
            Some(draft)
        }
    };
    if let Some(d) = &shot {
        // The whole submission must fit the intake's cap with the picture.
        let est = d.png.len().div_ceil(3) * 4
            + diagnostics_json.as_deref().map_or(0, str::len)
            + serde_json::to_string(&text).map_or(0, |t| t.len())
            + 4096;
        if est > k2_core::product_feedback::wire::MAX_BODY_WITH_SCREENSHOT {
            return refuse(
                "413 Payload Too Large",
                "submission_too_large",
                concat!("With the screenshot and the ", product_name!(), " details together this is over 3 MB. Leave out some details or attach a smaller picture."),
            );
        }
    }
    let now = now_ms();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let follows = match b.follows.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        None => None,
        Some(t) => match follows_ok(&conn, c, t) {
            Ok(true) => Some(t.to_string()),
            Ok(false) => return bad_follows(),
            Err(e) => return db_err(e),
        },
    };
    if c.is_agent() {
        match store::agent_limit(&conn, &c.sender, now) {
            Ok(None) => {}
            Ok(Some(l)) => {
                return resp(
                    "429 Too Many Requests",
                    json!({ "ok": false, "error": "agent_limit", "message": l.message(), "retryAfterSecs": l.retry_after_secs() }),
                )
            }
            Err(e) => return db_err(e),
        }
    }
    let n = store::NewRow {
        id: pf::new_client_id(),
        sender_kind: c.kind.to_string(),
        sender: c.sender.clone(),
        client: client.to_string(),
        category: category.to_string(),
        body: text,
        contact_email: contact,
        meta_json: meta(c, client, &b, agent.as_ref()).to_string(),
        diagnostics_json,
        screenshot: shot.as_ref().map(|d| store::NewShot {
            png: (*d.png).clone(),
            sha256: d.sha256.clone(),
            meta_json: serde_json::to_string(&d.meta()).expect("meta serializes"),
        }),
        follows,
    };
    let row = match store::insert(&conn, &n, now) {
        Ok(r) => r,
        Err(e) => return db_err(e),
    };
    drop(conn);
    if let Some(d) = draft_id {
        pf::diagnostics::drop_draft(&d);
    }
    if let Some(d) = &shot {
        pf::screenshot::drop_draft(&d.id);
    }
    emit_row(&row.id, State::Queued, None);
    drain::kick();
    // Saved under a hold (no Connect pairing): say why it waits.
    let held = drain::hold().filter(drain::Hold::saves_new_reports);
    let message = match &held {
        Some(h) => h.message(),
        None => format!("Saved on this server; it sends to {} as soon as it can.", k2_core::brand::COMPANY_NAME),
    };
    ok(json!({
        "id": row.id,
        "state": row.state.as_str(),
        "held": held.as_ref().map(drain::Hold::code),
        "service": service_json(),
        "message": message,
    }))
}

fn list(c: &Caller, params: &HashMap<String, String>) -> CliResponse {
    let state = match params.get("state").map(String::as_str).filter(|s| !s.is_empty()) {
        None => None,
        Some(s) => match State::parse(s) {
            Some(st) => Some(st),
            None => return bad("bad_state", "state is one of queued, sending, sent, failed, refused, cancelled."),
        },
    };
    let limit = match params.get("limit").filter(|s| !s.is_empty()) {
        None => 50,
        Some(l) => match l.parse::<i64>() {
            Ok(n) if (1..=200).contains(&n) => n,
            _ => return bad("bad_limit", "limit is 1 to 200."),
        },
    };
    let db = k2_core::db::shared();
    let rows = {
        let conn = db.lock();
        let sender = if c.admin { None } else { Some(c.sender.as_str()) };
        match store::list(&conn, sender, state, limit) {
            Ok(r) => r,
            Err(e) => return db_err(e),
        }
    };
    let items: Vec<J> = rows.iter().map(|r| row_json(c, r, false, false)).collect();
    // Someone looked: ask the makers for news (at most every 10 minutes).
    crate::product_feedback_replies::on_demand();
    ok(json!({ "items": items, "all": c.admin }))
}

// ── the makers' news (docs/product-feedback-replies-v1.md) ────────────

fn bad_follows() -> CliResponse {
    bad(
        "bad_follows",
        concat!("follows names the ticket of a report you sent (its ticketId in ", cli_name!(), " send-feedback show <id> --json)."),
    )
}

/// Whether `ticket` is the intake id of a sent report `c` may read (its
/// sender, or the owner).
fn follows_ok(conn: &rusqlite::Connection, c: &Caller, ticket: &str) -> rusqlite::Result<bool> {
    if !replies::is_ticket_id(ticket) {
        return Ok(false);
    }
    let senders: Vec<String> = {
        let mut stmt = conn.prepare("SELECT sender FROM product_feedback_outbox WHERE remote_id = ?1 AND state = 'sent'")?;
        let rows = stmt.query_map([ticket], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let v = c.viewer();
    Ok(senders.iter().any(|s| replies::roles(&v, s).visible()))
}

fn flag(params: &HashMap<String, String>, k: &str) -> bool {
    params.get(k).is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"))
}

fn reply_json(v: &replies::Viewer<'_>, r: &replies::Stored) -> J {
    json!({
        "replyId": r.reply_id,
        "kind": r.kind,
        "createdAt": r.created_at,
        "author": if r.is_message() { json!(r.author) } else { J::Null },
        "text": if r.is_message() { json!(r.body) } else { J::Null },
        "status": r.status,
        "statusLine": replies::status_line(&r.status, r.version.as_deref()),
        "version": r.version,
        "duplicateOf": r.duplicate_of,
        "unread": replies::unread_for(v, r),
    })
}

#[derive(Debug, Default, Deserialize)]
struct ReplyBody {
    id: Option<String>,
    text: Option<String>,
}

/// `POST reply {id, text}`: answer the makers about a sent report.
fn reply(c: &Caller, body: &[u8]) -> CliResponse {
    let b: ReplyBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let policy = settings::load().agent_policy();
    if let Some(r) = send_gate(c, &policy, false) {
        return r;
    }
    let id = b.id.as_deref().unwrap_or("").trim().to_string();
    let row = match find(c, &id) {
        Ok(r) => r,
        Err(r) => return r,
    };
    // Only its sender and the owner (an Admin answers only their own).
    if !replies::roles(&c.viewer(), &row.sender).visible() {
        return refuse(
            "403 Forbidden",
            "not_your_report",
            "Only the person or agent who sent this feedback, or the server's owner, can answer about it.",
        );
    }
    let ticket = match (row.state, row.remote_id.as_deref()) {
        (State::Sent, Some(t)) => t.to_string(),
        _ => {
            return refuse(
                "409 Conflict",
                "not_sent_yet",
                format!("{id} isn't sent yet ({}), so there is nothing to answer yet.", row.state.as_str()),
            )
        }
    };
    let text = match replies::answers::clean_text(b.text.as_deref().unwrap_or("")) {
        Ok(t) => t,
        Err((code, msg)) => return bad(code, msg),
    };
    let now = now_ms();
    let db = k2_core::db::shared();
    let conn = db.lock();
    match replies::status_of(&conn, &row.id) {
        Ok(Some(s)) if s.closed() => {
            return refuse(
                "409 Conflict",
                "ticket_closed",
                format!(
                    "{} closed this report ({}). If it still happens, send new feedback that follows it: {} send-feedback \"<what still happens>\" --follows {ticket}",
                    k2_core::brand::COMPANY_NAME,
                    s.line(),
                    cli_name!()
                ),
            )
        }
        Ok(_) => {}
        Err(e) => return db_err(e),
    }
    if c.is_agent() {
        match store::agent_limit(&conn, &c.sender, now) {
            Ok(None) => {}
            Ok(Some(l)) => {
                return resp(
                    "429 Too Many Requests",
                    json!({ "ok": false, "error": "agent_limit", "message": l.message(), "retryAfterSecs": l.retry_after_secs() }),
                )
            }
            Err(e) => return db_err(e),
        }
    }
    let n = replies::answers::NewAnswer {
        id: replies::answers::new_message_id(),
        client_id: row.id.clone(),
        ticket_id: ticket,
        sender_kind: c.kind.to_string(),
        sender: c.sender.clone(),
        body: text,
    };
    let a = match replies::answers::insert(&conn, &n, now) {
        Ok(a) => a,
        Err(e) => return db_err(e),
    };
    drop(conn);
    emit_row(&row.id, row.state, None);
    crate::product_feedback_replies::kick_answers();
    ok(json!({
        "id": row.id,
        "messageId": a.id,
        "state": a.state.as_str(),
        "service": service_json(),
        "message": format!("Saved on this server; your answer goes to {} as soon as it can.", k2_core::brand::COMPANY_NAME),
    }))
}

fn replies_get(c: &Caller, params: &HashMap<String, String>) -> CliResponse {
    if flag(params, "open") {
        crate::product_feedback_replies::on_demand();
    }
    let only_unread = flag(params, "unread");
    let v = c.viewer();
    let db = k2_core::db::shared();
    let (rows, fetch) = {
        let conn = db.lock();
        let rows = match replies::visible(&conn, &v) {
            Ok(r) => r,
            Err(e) => return db_err(e),
        };
        let fetch = match replies::load_state(&conn) {
            Ok(s) => s,
            Err(e) => return db_err(e),
        };
        (rows, fetch)
    };
    // By ticket, in the order the store gives (oldest reply first).
    let mut order: Vec<String> = Vec::new();
    let mut by_ticket: HashMap<String, Vec<&replies::Stored>> = HashMap::new();
    for r in &rows {
        if !by_ticket.contains_key(&r.ticket_id) {
            order.push(r.ticket_id.clone());
        }
        by_ticket.entry(r.ticket_id.clone()).or_default().push(r);
    }
    let total_unread = rows.iter().filter(|r| replies::unread_for(&v, r)).count();
    let mut tickets: Vec<(i64, J)> = Vec::new();
    for t in order {
        let list = &by_ticket[&t];
        let last = list.last().expect("a ticket has a reply");
        let unread = list.iter().filter(|r| replies::unread_for(&v, r)).count();
        if only_unread && unread == 0 {
            continue;
        }
        let shown: Vec<J> = list
            .iter()
            .filter(|r| !only_unread || replies::unread_for(&v, r))
            .map(|r| reply_json(&v, r))
            .collect();
        // The feedback it answers, while this server still keeps it.
        let feedback = {
            let conn = db.lock();
            store::get(&conn, &last.client_id).ok().flatten()
        };
        let feedback = feedback.map(|f| {
            json!({
                "id": f.id,
                "category": f.category,
                "text": f.body,
                "createdAt": f.created_at,
                "sentAt": f.sent_at,
                "state": f.state.as_str(),
                "mine": f.sender == c.sender,
                "sender": sender_label(&f.sender),
                "senderKind": f.sender_kind,
            })
        });
        let (status, mine) = {
            let conn = db.lock();
            let status = match replies::status_of(&conn, &last.client_id) {
                Ok(s) => s,
                Err(e) => return db_err(e),
            };
            let mine = match replies::answers::for_report(&conn, &last.client_id) {
                Ok(a) => a,
                Err(e) => return db_err(e),
            };
            (status, mine)
        };
        let closed = status.as_ref().is_some_and(replies::Status::closed);
        let can_reply = !closed && feedback.as_ref().is_some_and(|f| f["state"] == json!("sent"));
        tickets.push((
            last.created_at,
            json!({
                "ticketId": t,
                "clientId": last.client_id,
                "status": status.as_ref().map(|s| s.status.as_str()),
                "statusVersion": status.as_ref().and_then(|s| s.version.as_deref()),
                "statusLine": status.as_ref().map(replies::Status::line),
                "duplicateOf": status.as_ref().and_then(|s| s.duplicate_of.as_deref()),
                "closed": closed,
                "canReply": can_reply,
                "unread": unread,
                "feedback": feedback,
                "senderKind": last.sender_kind,
                "replies": shown,
                "answers": mine.iter().map(answer_json).collect::<Vec<J>>(),
            }),
        ));
    }
    // The ticket with the newest reply first.
    tickets.sort_by_key(|t| std::cmp::Reverse(t.0));
    let blocked = fetch.last_result.as_deref() == Some(replies::BLOCKED) && now_ms() < fetch.hold_until;
    let tickets: Vec<J> = tickets.into_iter().map(|(_, j)| j).collect();
    ok(json!({
        "tickets": tickets,
        "unread": total_unread,
        "fetch": {
            "lastAttemptAt": fetch.last_attempt_at,
            "lastOkAt": fetch.last_ok_at,
            "result": fetch.last_result.as_deref().map(|r| r.split(": ").next().unwrap_or(r)),
            // 403 box_blocked: this server stopped asking, and says so.
            "blocked": blocked,
            "message": blocked.then(|| format!(
                "{} blocked this server's feedback, so it stopped asking for replies for a week. Write to {} if you think that's wrong.",
                k2_core::brand::COMPANY_NAME,
                pf::CONTACT_ADDRESS
            )),
        },
    }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadBody {
    reply_ids: Option<Vec<String>>,
    #[serde(default)]
    all: bool,
}

fn replies_read(c: &Caller, body: &[u8]) -> CliResponse {
    let b: ReadBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let ids = match (&b.reply_ids, b.all) {
        (Some(_), true) => return bad("ids_or_all", "Name replyIds or all, not both."),
        (None, false) => return bad("ids_required", "Name the replies (replyIds) or all: true."),
        (Some(ids), false) if ids.is_empty() || ids.len() > 500 => {
            return bad("ids_required", "replyIds is 1 to 500 reply ids.")
        }
        (Some(ids), false) => Some(ids.as_slice()),
        (None, true) => None,
    };
    let v = c.viewer();
    let db = k2_core::db::shared();
    let conn = db.lock();
    let marked = match replies::mark_read(&conn, &v, ids, now_ms()) {
        Ok(n) => n,
        Err(e) => return db_err(e),
    };
    let unread = match replies::visible(&conn, &v) {
        Ok(rows) => rows.iter().filter(|r| replies::unread_for(&v, r)).count(),
        Err(e) => return db_err(e),
    };
    ok(json!({ "marked": marked, "unread": unread }))
}

fn find(c: &Caller, id: &str) -> Result<Row, CliResponse> {
    let not_found = || refuse("404 Not Found", "not_found", format!("No feedback {id} you can see on this server."));
    if id.is_empty() {
        return Err(bad("id_required", "Name the feedback id (pf_…)."));
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    match store::get(&conn, id) {
        Ok(Some(r)) if visible(c, &r) => Ok(r),
        Ok(_) => Err(not_found()),
        Err(e) => Err(db_err(e)),
    }
}

fn show(c: &Caller, params: &HashMap<String, String>) -> CliResponse {
    let id = params.get("id").map(String::as_str).unwrap_or("").trim();
    let r = match find(c, id) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let on_box = if r.screenshot_meta.is_some() {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match store::has_screenshot(&conn, &r.id) {
            Ok(b) => b,
            Err(e) => return db_err(e),
        }
    } else {
        false
    };
    // Someone looked: ask the makers for news (at most every 10 minutes).
    crate::product_feedback_replies::on_demand();
    ok(json!({ "item": row_json(c, &r, true, on_box) }))
}

// ── the screenshot (prd-feedback-screenshot-v1 §5.2) ─────────────────

fn people_only() -> CliResponse {
    refuse(
        "403 Forbidden",
        "screenshot_people_only",
        concat!("Only a person can attach a screenshot, in the Send feedback dialog. Agents and ", cli_name!(), " send-feedback send text only."),
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShotBody {
    image: Option<String>,
    source: Option<String>,
    capture: Option<String>,
}

fn shot_refusal(e: &pf::screenshot::ShotError) -> CliResponse {
    let status = if e.code() == "screenshot_too_large" { "413 Payload Too Large" } else { "400 Bad Request" };
    refuse(status, e.code(), e.message())
}

fn data_url(png: &[u8]) -> String {
    use base64::Engine;
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
}

fn screenshot_put(c: &Caller, body: &[u8]) -> CliResponse {
    if c.passport {
        return people_only();
    }
    let b: ShotBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let source = b.source.as_deref().map(str::trim).unwrap_or("");
    if !pf::screenshot::SOURCES.contains(&source) {
        return bad("bad_screenshot", concat!("source is window (", product_name!(), "'s window) or file (an image the person chose)."));
    }
    let capture = b.capture.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let capture = match (source, capture) {
        ("window", Some(x)) if pf::screenshot::CAPTURES.contains(&x) => Some(x),
        ("window", _) => return bad("bad_screenshot", "A window picture says how it was taken: capture is page or webview."),
        (_, None) => None,
        (_, Some(_)) => return bad("bad_screenshot", concat!("capture is only for a picture of ", product_name!(), "'s window; leave it out for a file.")),
    };
    let image = b.image.as_deref().unwrap_or("");
    if image.trim().is_empty() {
        return bad("bad_screenshot", "image is the PNG, base64.");
    }
    let raw = match pf::screenshot::decode_base64(image) {
        Ok(r) => r,
        Err(e) => return shot_refusal(&e),
    };
    let n = match pf::screenshot::normalize(&raw) {
        Ok(n) => n,
        Err(e) => return shot_refusal(&e),
    };
    let d = pf::screenshot::put_draft(&c.sender, n, source, capture, now_ms());
    ok(json!({
        "draftId": d.id,
        "sha256": d.sha256,
        "bytes": d.png.len(),
        "width": d.width,
        "height": d.height,
        "source": d.source,
        "capture": d.capture,
        "expiresAt": d.created_at + pf::screenshot::DRAFT_TTL_MS,
    }))
}

fn screenshot_get(c: &Caller, params: &HashMap<String, String>) -> CliResponse {
    if c.passport {
        return people_only();
    }
    let draft_id = params.get("draftId").map(|s| s.trim()).filter(|s| !s.is_empty());
    let row_id = params.get("id").map(|s| s.trim()).filter(|s| !s.is_empty());
    match (draft_id, row_id) {
        (Some(id), None) => match pf::screenshot::get_draft(id, &c.sender, now_ms()) {
            Some(d) => ok(json!({
                "dataUrl": data_url(&d.png),
                "sha256": d.sha256,
                "bytes": d.png.len(),
                "width": d.width,
                "height": d.height,
                "source": d.source,
                "capture": d.capture,
            })),
            None => refuse(
                "410 Gone",
                "screenshot_expired",
                "That screenshot is gone from the server (it's kept an hour). Add it again.",
            ),
        },
        (None, Some(id)) => {
            let row = match find(c, id) {
                Ok(r) => r,
                Err(r) => return r,
            };
            let meta = row.screenshot_meta.as_deref().and_then(pf::screenshot::Meta::parse);
            let stored = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                match store::screenshot(&conn, id) {
                    Ok(s) => s,
                    Err(e) => return db_err(e),
                }
            };
            match (meta, stored) {
                (Some(m), Some(s)) => ok(json!({
                    "dataUrl": data_url(&s.png),
                    "sha256": s.sha256,
                    "bytes": s.png.len(),
                    "width": m.width,
                    "height": m.height,
                    "source": m.source,
                    "capture": m.capture,
                })),
                (Some(_), None) => refuse(
                    "404 Not Found",
                    "screenshot_not_on_box",
                    "This server no longer keeps that screenshot: it is deleted once the feedback is sent or cancelled.",
                ),
                (None, _) => refuse("404 Not Found", "no_screenshot", format!("{id} has no screenshot.")),
            }
        }
        _ => bad("draft_id_required", "Name one: draftId (a draft, pfs_…) or id (a feedback, pf_…)."),
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForgetBody {
    draft_id: Option<String>,
}

fn screenshot_forget(c: &Caller, body: &[u8]) -> CliResponse {
    if c.passport {
        return people_only();
    }
    let b: ForgetBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let id = b.draft_id.as_deref().unwrap_or("").trim();
    if id.is_empty() {
        return bad("draft_id_required", "Name the draft (draftId, pfs_…).");
    }
    // Idempotent: a draft already gone (or another person's) is not an error.
    let forgotten = pf::screenshot::forget_draft(id, &c.sender);
    ok(json!({ "draftId": id, "forgotten": forgotten }))
}

#[derive(Debug, Default, Deserialize)]
struct IdBody {
    id: Option<String>,
}

fn transition(c: &Caller, body: &[u8], is_retry: bool) -> CliResponse {
    let b: IdBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let id = b.id.as_deref().unwrap_or("").trim().to_string();
    let row = match find(c, &id) {
        Ok(r) => r,
        Err(r) => return r,
    };
    let now = now_ms();
    let changed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let r = if is_retry { store::retry(&conn, &id, now) } else { store::cancel(&conn, &id, now) };
        match r {
            Ok(c) => c,
            Err(e) => return db_err(e),
        }
    };
    if !changed {
        let (want, verb) = if is_retry { ("failed", "retry") } else { ("queued", "cancel") };
        return refuse(
            "409 Conflict",
            "wrong_state",
            format!("{id} is {}; you can {verb} only a {want} one.", row.state.as_str()),
        );
    }
    let st = if is_retry { State::Queued } else { State::Cancelled };
    emit_row(&id, st, None);
    if is_retry {
        drain::kick();
    }
    ok(json!({ "id": id, "state": st.as_str() }))
}

fn settings_get(c: &Caller) -> CliResponse {
    let s = settings::load();
    let policy = s.agent_policy();
    let hold = drain::hold();
    let agent_off = c.is_agent() && !policy.cli;
    let (can_send, why, message) = match (&hold, agent_off) {
        // No Connect pairing (0.47.6): a send is saved and waits, so it
        // can be sent; `why` and `message` say why it waits.
        (Some(h), false) if h.saves_new_reports() => (true, Some(h.code()), Some(h.message())),
        (Some(h), false) => (false, Some(h.code()), Some(h.message())),
        // An agent while agents may not report: what send answers
        // (agents_off), whatever the hold, except one that refuses
        // everyone (air-gap, sending off, no service), which send answers
        // first.
        (Some(h), true) if !h.saves_new_reports() => (false, Some(h.code()), Some(h.message())),
        (_, true) => (
            false,
            Some("agents_off"),
            Some(concat!("Agents don't report ", product_name!(), " problems on this server: a person hasn't allowed it.").to_string()),
        ),
        (None, false) => (true, None, None),
    };
    let remember = match &c.username {
        Some(u) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            match store::remember_diagnostics(&conn, u) {
                Ok(v) => json!(v),
                Err(e) => return db_err(e),
            }
        }
        None => J::Null,
    };
    let pending = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::pending_count(&conn).unwrap_or(0)
    };
    let parts: Vec<J> = settings::ATTACH_PARTS.iter().map(|(id, label)| json!({ "id": id, "label": label })).collect();
    ok(json!({
        "enabled": s.enabled && !k2_core::airgap::enabled(),
        // The agent switches as they apply (not asked = all off).
        "agents": policy.cli,
        "agentPlatform": policy.platform,
        "agentAttach": policy.attach,
        "agentDiagnostics": !policy.attach.is_empty(),
        "agentScopes": policy.scopes(),
        "agentsAsked": s.agents_asked(),
        "agentsAskedAt": s.agents_asked_at,
        "agentsAskedBy": s.agents_asked_by,
        "attachParts": parts,
        "rememberDiagnostics": remember,
        "canEdit": c.admin && !c.passport,
        "canSend": can_send,
        "why": why,
        "message": message,
        "endpoint": pf::endpoint(),
        "contactAddress": pf::CONTACT_ADDRESS,
        "senderKind": c.kind,
        "pending": pending,
        "service": settings_service(),
    }))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SettingsBody {
    enabled: Option<bool>,
    agents: Option<bool>,
    agent_platform: Option<bool>,
    /// A list of part ids, or `"none"` / `"all"` (or ids joined by commas).
    agent_attach: Option<J>,
    /// 0.46.11: `true` = every part, `false` = none.
    agent_diagnostics: Option<bool>,
    remember_diagnostics: Option<bool>,
}

/// `agentAttach` as part ids, checked.
fn attach_parts(v: &J) -> Result<Vec<String>, CliResponse> {
    let all = || settings::ATTACH_PARTS.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>();
    let ids: Vec<String> = match v {
        J::Array(a) => {
            let mut out = Vec::new();
            for x in a {
                match x.as_str() {
                    Some(s) => out.push(s.trim().to_string()),
                    None => return Err(bad("bad_attach_part", "agentAttach is a list of part ids (strings).")),
                }
            }
            out
        }
        J::String(s) => match s.trim() {
            "" | "none" => Vec::new(),
            "all" => all(),
            list => list.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect(),
        },
        _ => return Err(bad("bad_attach_part", "agentAttach is a list of part ids, or \"none\" or \"all\".")),
    };
    if ids.iter().any(|id| id == "none" || id == "all") && ids.len() > 1 {
        return Err(bad("bad_attach_part", "none and all stand alone in agentAttach."));
    }
    if ids.len() == 1 && ids[0] == "none" {
        return Ok(Vec::new());
    }
    if ids.len() == 1 && ids[0] == "all" {
        return Ok(all());
    }
    if let Some(unknown) = ids.iter().find(|id| !settings::is_attach_part(id)) {
        let known: Vec<&str> = settings::ATTACH_PARTS.iter().map(|(id, _)| *id).collect();
        return Err(bad(
            "bad_attach_part",
            format!("{unknown} isn't a part agents may attach. The parts: {} (or none). The versions always go.", known.join(", ")),
        ));
    }
    Ok(ids)
}

fn settings_post(c: &Caller, body: &[u8]) -> CliResponse {
    let b: SettingsBody = match parse(body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    if c.passport {
        return refuse(
            "403 Forbidden",
            "settings_people_only",
            concat!("Only a person signed in to this server changes these settings (the owner or an admin, with ", cli_name!(), " setup agent-reports or ", cli_name!(), " send-feedback settings)."),
        );
    }
    let agent_keys = b.agents.is_some() || b.agent_platform.is_some() || b.agent_attach.is_some() || b.agent_diagnostics.is_some();
    let server_keys = b.enabled.is_some() || agent_keys;
    if server_keys && !c.admin {
        return refuse("403 Forbidden", "admin_only", "Only the owner or an admin can change this server's feedback settings.");
    }
    if b.agent_attach.is_some() && b.agent_diagnostics.is_some() {
        return bad("attach_twice", "Send agentAttach (the parts) or the older agentDiagnostics, not both.");
    }
    let attach = match &b.agent_attach {
        None => None,
        Some(v) => match attach_parts(v) {
            Ok(p) => Some(p),
            Err(r) => return r,
        },
    };
    let before = settings::load();
    let was = before.agent_policy();
    // The parts alone can't be the answer (an older client's "Agents may
    // include K2 details" on a server nobody has asked yet): it would mark
    // the question answered with agents off, and the prompt never comes.
    if agent_keys && !before.agents_asked() && b.agents.is_none() && b.agent_platform.is_none() {
        return refuse(
            "409 Conflict",
            "answer_agents_first",
            "Choose first whether agents may report problems (agents: true or false); what they may attach goes with that answer.",
        );
    }
    // The answer, from what applies now (an unasked server starts all off).
    let cli = b.agents.unwrap_or(was.cli);
    let platform = b.agent_platform.unwrap_or(was.platform && cli);
    if platform && !cli {
        return bad(
            "platform_needs_agents",
            concat!("Agents report anything about ", product_name!(), " only while they report CLI problems too: turn agents on as well (agents: true)."),
        );
    }
    let attach = attach
        .or_else(|| b.agent_diagnostics.map(|on| if on { settings::ATTACH_PARTS.iter().map(|(id, _)| id.to_string()).collect() } else { Vec::new() }))
        .unwrap_or_else(|| was.attach.clone());
    if let Some(on) = b.remember_diagnostics {
        let Some(u) = c.username.as_deref() else {
            return refuse("403 Forbidden", "settings_people_only", "Only a person can remember this choice.");
        };
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Err(e) = store::set_remember_diagnostics(&conn, u, on) {
            return db_err(e);
        }
    }
    if server_keys {
        let mut s = before.clone();
        if let Some(v) = b.enabled {
            s.enabled = v;
        }
        if agent_keys {
            let by = c.username.clone().unwrap_or_else(|| c.sender.clone());
            s.answer(cli, platform, &attach, &by, now_ms());
        }
        if let Err(e) = settings::save(&s) {
            return CliResponse::internal_error(format!("save feedback settings: {e}"));
        }
        audit_changes(c, &before, &s);
        if agent_keys && !before.agents_asked() {
            // The first answer: the setup list's agent_reports row and card
            // go for everyone (`first_run::offers`).
            crate::first_run_routes::emit_changed(None);
        }
        if s.enabled {
            // Rows held while it was off may go now.
            drain::kick();
        }
        if teaching_changed(&before, &s) {
            // The AGENTS.md reporting section follows the switches.
            let _ = std::thread::Builder::new().name("feedback-agents-md".into()).spawn(|| {
                k2_core::workspace::skill_regen::sync_product_feedback_teaching_everywhere();
            });
        }
    }
    settings_get(c)
}

/// Whether what agents read about reporting changed (the AGENTS.md
/// section is composed from these).
fn teaching_changed(before: &settings::Settings, after: &settings::Settings) -> bool {
    k2_core::product_feedback::teach::agents_md_section(before) != k2_core::product_feedback::teach::agents_md_section(after)
}

/// The auth audit event for a change of a server key. The owner sees it in
/// Settings → Logs → Access Audit, beside the ticket rules and the other
/// server switches.
const SETTINGS_AUDIT_EVENT: &str = "product-feedback-settings";

/// One audit row per server key the write changed: who, the key (its wire
/// name) and old to new, as `ok <key> <old>-><new>` (the agent switches as
/// they applied: an unasked server's were off). A key set to the value it
/// had writes no row.
fn audit_changes(c: &Caller, before: &settings::Settings, after: &settings::Settings) {
    let word = |on: bool| if on { "on" } else { "off" }.to_string();
    let parts = |p: &[String]| if p.is_empty() { "none".to_string() } else { p.join(",") };
    let (was, now) = (before.agent_policy(), after.agent_policy());
    let asked = |s: &settings::Settings| if s.agents_asked() { "yes" } else { "no" }.to_string();
    for (key, old, new) in [
        ("enabled", word(before.enabled), word(after.enabled)),
        // The first answer, even a "no" that moves no switch.
        ("agentsAsked", asked(before), asked(after)),
        ("agents", word(was.cli), word(now.cli)),
        ("agentPlatform", word(was.platform), word(now.platform)),
        ("agentAttach", parts(&was.attach), parts(&now.attach)),
    ] {
        if old != new {
            k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
                SETTINGS_AUDIT_EVENT,
                &c.sender,
                format!("ok {key} {old}->{new}"),
                "-",
                "-",
                "cli",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_sets() {
        for p in [DIAGNOSTICS, SEND, RETRY, CANCEL, SCREENSHOT_FORGET, REPLIES_READ, REPLY] {
            assert!(is_post_only(p), "{p}");
        }
        for p in [LIST, SHOW, SETTINGS, SCREENSHOT, REPLIES] {
            assert!(!is_post_only(p), "{p}");
        }
        assert!(!is_route("/cli/feedback/create"));
        assert!(GET_ROUTES.iter().chain(POST_ROUTES).all(|p| p.starts_with("/cli/product-feedback/")));
    }

    fn must(w: Who) -> Caller {
        match caller(&w) {
            Ok(c) => c,
            Err(r) => panic!("refused: {}", r.body),
        }
    }

    #[test]
    fn app_passes_and_api_keys_are_refused() {
        let r = caller(&Who::Wrong).unwrap_err();
        assert_eq!(r.status, "403 Forbidden");
        assert!(r.body.contains("product_feedback_wrong_credential"));
        let a = must(Who::Agent { project_id: "p".into(), session_id: "s".into() });
        assert_eq!((a.kind, a.sender.as_str(), a.passport, a.admin), ("agent", "agent:p", true, false));
        let s = must(Who::Shell { project_id: "p".into(), session_id: "s".into() });
        assert_eq!((s.kind, s.passport), ("person", true));
        let m = must(Who::Login { username: "al".into(), role: Role::Member });
        assert!(!m.admin);
        let a = must(Who::Login { username: "ad".into(), role: Role::Admin });
        assert!(a.admin);
        // Replies: the owner token and an Owner login read every one; an
        // Admin is not the owner.
        assert!(!a.owner, "an Admin reads only their own replies");
        assert!(must(Who::Owner).owner);
        assert!(must(Who::Login { username: "ow".into(), role: Role::Owner }).owner);
        assert!(!m.owner && !s.owner);
    }

    #[test]
    fn only_the_screenshot_upload_gets_the_bigger_body() {
        assert_eq!(max_body(SCREENSHOT), 3 * 1024 * 1024);
        for p in GET_ROUTES.iter().chain(POST_ROUTES).filter(|p| **p != SCREENSHOT) {
            assert_eq!(max_body(p), MAX_BODY, "{p}");
        }
        assert!(too_large(SCREENSHOT).body.contains("screenshot_too_large"));
        assert!(too_large(SEND).body.contains("body_too_large"));
        // Both front doors read the per-path cap (and the refusal for it).
        for (file, src) in [
            ("routes/dispatcher.rs", include_str!("routes/dispatcher.rs")),
            ("cell_server.rs", include_str!("cell_server.rs")),
        ] {
            assert!(src.contains("product_feedback_routes::max_body(p)"), "{file} doesn't use max_body");
            assert!(src.contains("product_feedback_routes::too_large(p)"), "{file} doesn't use too_large(p)");
            assert!(!src.contains("product_feedback_routes::MAX_BODY"), "{file} still uses the fixed cap");
        }
    }

    #[test]
    fn every_passport_is_refused_on_the_screenshot_routes() {
        let agent = must(Who::Agent { project_id: "p".into(), session_id: "s".into() });
        let shell = must(Who::Shell { project_id: "p".into(), session_id: "s".into() });
        for c in [&agent, &shell] {
            for r in [
                screenshot_put(c, br#"{"image":"x","source":"file"}"#),
                screenshot_get(c, &HashMap::from([("draftId".to_string(), "pfs_x".to_string())])),
                screenshot_forget(c, br#"{"draftId":"pfs_x"}"#),
                send(c, br#"{"text":"x","screenshot":{"draftId":"pfs_x","sha256":"00"}}"#),
            ] {
                assert_eq!(r.status, "403 Forbidden", "{}", r.body);
                assert!(r.body.contains("screenshot_people_only"), "{}", r.body);
            }
        }
    }

    #[test]
    fn upload_checks_source_capture_and_bytes() {
        use base64::Engine;
        let me = must(Who::Login { username: "shot-route-test".into(), role: Role::Member });
        let png = k2_core::product_feedback::screenshot::fixture::png(12, 9);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let put = |body: J| screenshot_put(&me, body.to_string().as_bytes());
        for (body, code) in [
            (json!({"image": b64, "source": "screen"}), "bad_screenshot"),
            (json!({"image": b64, "source": "window"}), "bad_screenshot"),
            (json!({"image": b64, "source": "window", "capture": "native"}), "bad_screenshot"),
            (json!({"image": b64, "source": "file", "capture": "page"}), "bad_screenshot"),
            (json!({"image": "%%% not base64", "source": "file"}), "bad_screenshot"),
            (json!({"image": base64::engine::general_purpose::STANDARD.encode(b"GIF89a not a png"), "source": "file"}), "bad_screenshot"),
        ] {
            let r = put(body.clone());
            assert_eq!(r.status, "400 Bad Request", "{body}: {}", r.body);
            assert!(r.body.contains(code), "{}", r.body);
        }
        let big = base64::engine::general_purpose::STANDARD.encode(vec![7u8; pf::screenshot::MAX_BYTES + 10]);
        let r = put(json!({"image": big, "source": "file"}));
        assert_eq!(r.status, "413 Payload Too Large", "{}", r.body);
        assert!(r.body.contains("screenshot_too_large"));

        let r = put(json!({"image": b64, "source": "window", "capture": "page"}));
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let v: J = serde_json::from_str(&r.body).unwrap();
        assert_eq!((v["width"].clone(), v["height"].clone(), v["capture"].clone()), (json!(12), json!(9), json!("page")));
        let id = v["draftId"].as_str().unwrap().to_string();
        let g = screenshot_get(&me, &HashMap::from([("draftId".to_string(), id.clone())]));
        let gv: J = serde_json::from_str(&g.body).unwrap();
        let url = gv["dataUrl"].as_str().unwrap();
        let bytes = base64::engine::general_purpose::STANDARD.decode(url.strip_prefix("data:image/png;base64,").unwrap()).unwrap();
        assert_eq!(pf::screenshot::sha256_hex(&bytes), v["sha256"].as_str().unwrap(), "the hash is of the bytes the person sees");
        // Someone else can't see it; forget is the owner's.
        let other = must(Who::Login { username: "shot-route-other".into(), role: Role::Member });
        let g = screenshot_get(&other, &HashMap::from([("draftId".to_string(), id.clone())]));
        assert_eq!(g.status, "410 Gone", "{}", g.body);
        let f: J = serde_json::from_str(&screenshot_forget(&other, json!({"draftId": id}).to_string().as_bytes()).body).unwrap();
        assert_eq!(f["forgotten"], json!(false));
        let f: J = serde_json::from_str(&screenshot_forget(&me, json!({"draftId": id}).to_string().as_bytes()).body).unwrap();
        assert_eq!(f["forgotten"], json!(true));
        let g = screenshot_get(&me, &HashMap::from([("draftId".to_string(), id)]));
        assert_eq!(g.status, "410 Gone", "Remove forgot it");
    }
}
