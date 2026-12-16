//! O3 — the Microsoft 365 / Exchange Online mail backend, over the
//! **Microsoft Graph REST API** (prd-email-oauth-providers-v1 §5b/§9).
//! Microsoft rows are `kind='graph'` (NOT `'imap'`): Graph is a PEER
//! backend behind the exact same §17.5 seam the local Stalwart and
//! linked-IMAP backends sit behind. Everything above talks to the
//! [`ReadBackend`]/[`ManageBackend`] traits and never learns Graph
//! exists — untrusted-content markers, masked ownership, body-shaping,
//! and the opaque message-id token all stay at the route/ops layer.
//!
//! WHY GRAPH, NOT IMAP (prd §0): Microsoft treats IMAP as legacy
//! (basic-auth IMAP already killed, OAuth-IMAP at risk). Graph is the
//! API Microsoft invests in, its mail scopes are device-flow-eligible
//! (uniform local/remote, no loopback), and clean REST is easier to
//! maintain than IMAP's quirks. There is NO IMAP path for Microsoft.
//!
//! AUTH (prd §6): every request is Bearer-authed with a fresh access
//! token from the O1 engine ([`oauth::access_token_for`] with
//! [`OauthProvider::Microsoft`]) — refresh within the 60 s skew, persist
//! the refreshed expiry back to the row, and (Microsoft ROTATES refresh
//! tokens) the O1 engine re-vaults the newest bundle. The token lives
//! ONLY inside [`RealGraphHttp`]'s reqwest call — never a column, never a
//! log line, never in an error, and the injected [`GraphHttp`] test seam
//! never even sees it.
//!
//! DELETE = MOVE to Deleted Items (`deleteditems`), NEVER a hard
//! `DELETE /messages/{id}` (prd §11.12 — the same no-permanent-delete
//! guarantee as wave-3 IMAP). There is deliberately no code path in this
//! module that issues an HTTP DELETE against a message.
//!
//! ⚠ LIVE-BOX functions (genuinely-uncertain live-server behavior —
//! verify against a real M365 account on a live box before trusting edge
//! cases):
//!   1. [`build_list_query`] — Graph forbids combining `$search` with
//!      `$filter`/`$orderby` (a `$search` request DROPS both here). The
//!      exact `$search` matching semantics + whether some tenants reject
//!      `$search` on `/messages` are the uncertain bits.
//!   2. [`path_encode`] / message-id opacity — Graph message ids are
//!      opaque and can carry URL-reserved bytes; they are percent-encoded
//!      into the path. Whether every tenant's ids survive a round-trip
//!      through `move`/`$value` verbatim is the live check.
//!   3. [`GraphBackend::send`] throttling — a 429 carries a `Retry-After`
//!      (seconds); it is honored with a bounded, capped retry. The exact
//!      per-endpoint throttle thresholds are only observable live.
//!
//! **No real network in this module's tests.** Every Graph effect goes
//! through the injected [`GraphHttp`] trait, so the unit tests drive a
//! scripted mock (canned responses + a request recorder) — no M365, no
//! token, no sends, ever (house rule / prd §11.16).

use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64URL;
use base64::Engine as _;

use crate::mail::external::read_oauth_fields;
use crate::mail::jmap::{AttachmentMeta, EmailFull, EmailSummary, MailAddr};
use crate::mail::messages::{
    iso_to_unix, ListError, ListFilter, MailFolder, ManageBackend, ManageOutcome, ReadBackend,
};
use crate::mail::oauth::{form_encode, OauthProvider, ReqwestHttp};
use crate::mail::secrets::FileSecretStore;
use k2_core::db::schema::MailExternalInbox;
use k2_core::brand::PRODUCT_NAME;

/// The Graph v1.0 base. Microsoft mail is HTTPS to graph.microsoft.com —
/// the row's `host`/`tls` (IMAP-shaped) are UNUSED for graph rows. A
/// `provider-fakes` test build may point it at the provider fakes
/// ([`crate::mail::oauth::graph_base`]); release builds can't.
fn graph_base() -> String {
    crate::mail::oauth::graph_base()
}

/// The opaque-token discriminator for a Graph message id: the backend
/// `email_id` inside the seam's `m_<b64url(address\n<email_id>)>` token
/// is `graph:<message-id>` — disjoint from IMAP's `uid:…` and JMAP's
/// bare ids (prd §5b).
const GRAPH_ID_PREFIX: &str = "graph:";

/// `$select` for the summaries list (envelope only — no body rides it).
const SUMMARY_SELECT: &str =
    "id,subject,receivedDateTime,from,toRecipients,isRead,hasAttachments,conversationId";

/// `$select` for one full message: envelope + body + the raw internet
/// headers (Authentication-Results → the §8.1 SPF/DKIM/DMARC verdicts).
const FULL_SELECT: &str = "id,subject,receivedDateTime,from,toRecipients,ccRecipients,isRead,\
     hasAttachments,conversationId,body,internetMessageHeaders";

/// Graph's inline attachment limits (PRD §3.3 / MCS-A4): one file attachment
/// may carry at most 3 MB, and one request at most 4 MB. Bigger files need
/// an upload session on the draft, which K2 does not build yet — they
/// answer `attachment_too_large` instead.
pub const GRAPH_INLINE_ATTACHMENT_MAX: usize = 3 * 1024 * 1024;
pub const GRAPH_REQUEST_MAX: usize = 4 * 1024 * 1024;

/// One attachment K2 hands to Graph (the caller already read + capped it).
pub struct GraphAttachment<'a> {
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

/// A Graph send/draft failure. `TooLarge` is the caller's to fix (400
/// `attachment_too_large`); `NotFound` is the masked missing source
/// message; `Engine` is everything else (no token, no body in the text).
#[derive(Debug, PartialEq, Eq)]
pub enum GraphSendError {
    TooLarge(String),
    NotFound(String),
    Engine(String),
}

impl std::fmt::Display for GraphSendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GraphSendError::TooLarge(h) | GraphSendError::NotFound(h) | GraphSendError::Engine(h) => {
                f.write_str(h)
            }
        }
    }
}

/// What a Graph send handed to Microsoft (for the outbox trail). Never the
/// body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphReceipt {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub subject: String,
    pub attachments: Vec<String>,
}

/// Refuse attachments Graph won't take inline: any file over 3 MB, or a
/// set whose base64 (+ the message) would push one request past 4 MB.
pub fn check_inline_attachments(atts: &[GraphAttachment], body_len: usize) -> Result<(), GraphSendError> {
    let mut total = body_len;
    for a in atts {
        if a.bytes.len() > GRAPH_INLINE_ATTACHMENT_MAX {
            return Err(GraphSendError::TooLarge(format!(
                "attachment '{}' is {} bytes — Microsoft 365 inboxes take attachments up to 3 MB \
                 each in this {PRODUCT_NAME} version (larger files need an upload session, not built yet); \
                 share a link instead",
                a.filename,
                a.bytes.len()
            )));
        }
        // base64 grows 4/3, plus the JSON wrapper.
        total = total.saturating_add(a.bytes.len().div_ceil(3) * 4 + 512);
    }
    if total > GRAPH_REQUEST_MAX {
        return Err(GraphSendError::TooLarge(format!(
            "attachments total too large for one Microsoft 365 request (~{total} bytes encoded, \
             max 4 MB) — send fewer or smaller files, or share a link"
        )));
    }
    Ok(())
}

fn recipients_json(list: &[String]) -> Vec<serde_json::Value> {
    list.iter().map(|a| serde_json::json!({ "emailAddress": { "address": a } })).collect()
}

fn file_attachment_json(a: &GraphAttachment) -> serde_json::Value {
    use base64::engine::general_purpose::STANDARD;
    serde_json::json!({
        "@odata.type": "#microsoft.graph.fileAttachment",
        "name": a.filename,
        "contentType": a.content_type,
        "contentBytes": STANDARD.encode(a.bytes),
    })
}

/// Throttling (⚠ LIVE-BOX #3): bounded retries on a 429, and a hard cap
/// on how long a single `Retry-After` may park a request (a hostile /
/// buggy header must never hang the daemon).
const MAX_THROTTLE_RETRIES: u32 = 3;
const RETRY_AFTER_CAP_SECS: u64 = 60;

// ─────────────────────────────────────────────────────────────────────
// The injected HTTP seam (production: RealGraphHttp; tests: a mock)
// ─────────────────────────────────────────────────────────────────────

/// One HTTP verb Graph uses. Mail never uses `Delete` — this module has
/// no permanent-delete path for a MESSAGE (delete = move to Deleted
/// Items). `Delete` exists only for calendar EVENTS (MCS3,
/// `mail::calendar_graph`): a draft event the agent may delete, which
/// Exchange keeps in Deleted Items too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphMethod {
    Get,
    Post,
    Patch,
    Delete,
}

impl GraphMethod {
    fn as_str(self) -> &'static str {
        match self {
            GraphMethod::Get => "GET",
            GraphMethod::Post => "POST",
            GraphMethod::Patch => "PATCH",
            GraphMethod::Delete => "DELETE",
        }
    }
}

/// A raw Graph reply. `body` may hold message content (a read body is
/// EXTERNAL UNTRUSTED input) and `retry_after` is the throttle hint —
/// deliberately NOT `Debug` (never dump a response wholesale to a log).
pub struct GraphResponse {
    pub status: u16,
    /// Parsed `Retry-After` (seconds) on a 429, if present.
    pub retry_after: Option<u64>,
    pub body: String,
}

/// Every network effect the Graph backend performs, behind ONE trait so
/// the whole module unit-tests with a scripted mock — no real network,
/// no token, ever. The production impl ([`RealGraphHttp`]) adds the
/// Bearer token INSIDE this seam, so a token never crosses the trait
/// boundary and callers/tests never handle one.
pub trait GraphHttp: Send + Sync {
    /// One authed JSON request. `url` is absolute (`GRAPH_BASE` + path).
    /// `body` `None` = no request body. The impl adds `Authorization:
    /// Bearer …`; the caller never sees it.
    fn send(
        &self,
        method: GraphMethod,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<GraphResponse, String>;
    /// [`Self::send`] with extra request headers (MCS3 calendars:
    /// `Prefer: outlook.timezone="UTC"`). Never an Authorization header —
    /// the impl adds that. The default drops the headers (mail mocks).
    fn send_with(
        &self,
        method: GraphMethod,
        url: &str,
        body: Option<&serde_json::Value>,
        headers: &[(&'static str, String)],
    ) -> Result<GraphResponse, String> {
        let _ = headers;
        self.send(method, url, body)
    }
    /// Authed GET of raw bytes (attachment `$value`, raw-message MIME
    /// `$value`) — kept off [`Self::send`] so binary never round-trips
    /// through a `String`.
    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, String>;
}

/// The production Graph HTTP client. Holds ONLY the inbox row id — the
/// OAuth fields + token are read/minted fresh per request via the O1
/// engine (mirrors `external_imap::oauth_login`), so a rotated Microsoft
/// refresh token and a refreshed expiry are always the latest. The token
/// is never logged, never placed in an error, never stored on the struct.
pub struct RealGraphHttp {
    inbox_id: String,
}

impl RealGraphHttp {
    pub fn new(inbox_id: impl Into<String>) -> Self {
        Self { inbox_id: inbox_id.into() }
    }

    /// Mint a fresh Bearer access token for this row via the O1 engine
    /// (refresh within the 60 s skew; persist the refreshed expiry). A
    /// `graph` row MUST be `provider='microsoft'` — anything else is a
    /// loud config error, never a silent wrong-provider call. The token
    /// is returned by value to the ONE reqwest call site and never logged.
    fn bearer_token(&self) -> Result<String, String> {
        let auth = read_oauth_fields(&self.inbox_id)?;
        if auth.auth_kind != crate::mail::external::AUTH_OAUTH {
            return Err(format!(
                "graph inbox {} is not an oauth row (auth_kind='{}') — re-link it",
                self.inbox_id, auth.auth_kind
            ));
        }
        let provider_str = auth.provider.as_deref().unwrap_or("");
        let provider = OauthProvider::from_str(provider_str).ok_or_else(|| {
            format!(
                "graph inbox {} has unrecognized provider '{provider_str}' — re-link it",
                self.inbox_id
            )
        })?;
        if provider != OauthProvider::Microsoft {
            return Err(format!(
                "graph inbox {} provider '{provider_str}' is not microsoft — the Graph backend \
                 serves Microsoft 365 only",
                self.inbox_id
            ));
        }
        let secrets = FileSecretStore::default();
        let http = ReqwestHttp::default();
        let now = chrono::Utc::now().timestamp();
        // MCS1: minted by the client that linked the row (never a swapped
        // BYO app); the refreshed expiry + granted scopes persist inside.
        crate::mail::external::fresh_access_token(
            &self.inbox_id,
            provider,
            auth.token_expires_at,
            &secrets,
            &http,
            now,
        )
        .map_err(|e| format!("graph inbox {}: {e}", self.inbox_id))
    }

    fn client() -> Result<reqwest::blocking::Client, String> {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(k2_core::control_hosts::same_host_redirects())
            .build()
            .map_err(|e| format!("graph http client: {e}"))
    }
}

/// Parse a `Retry-After` header value (delta-seconds form; an HTTP-date
/// form is ignored — the caller's cap handles the missing hint).
fn parse_retry_after(v: Option<&str>) -> Option<u64> {
    v.and_then(|s| s.trim().parse::<u64>().ok())
}

impl GraphHttp for RealGraphHttp {
    fn send(
        &self,
        method: GraphMethod,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<GraphResponse, String> {
        self.send_with(method, url, body, &[])
    }

    fn send_with(
        &self,
        method: GraphMethod,
        url: &str,
        body: Option<&serde_json::Value>,
        headers: &[(&'static str, String)],
    ) -> Result<GraphResponse, String> {
        let token = self.bearer_token()?;
        let client = Self::client()?;
        let mut req = match method {
            GraphMethod::Get => client.get(url),
            GraphMethod::Post => client.post(url),
            GraphMethod::Patch => client.patch(url),
            GraphMethod::Delete => client.delete(url),
        }
        // The token rides ONLY this header, on this one call — never
        // logged, never echoed into an error below.
        .bearer_auth(&token)
        .header("Accept", "application/json");
        for (k, v) in headers {
            if !k.eq_ignore_ascii_case("authorization") {
                req = req.header(*k, v.as_str());
            }
        }
        if let Some(b) = body {
            let payload = serde_json::to_string(b)
                .map_err(|e| format!("graph {} body serialize: {e}", method.as_str()))?;
            req = req.header("Content-Type", "application/json").body(payload);
        }
        // reqwest's transport error carries the URL/host, never the body
        // or the Authorization header.
        let resp = req
            .send()
            .map_err(|e| format!("graph {} {}: {e}", method.as_str(), redact_url(url)))?;
        let status = resp.status().as_u16();
        let retry_after = parse_retry_after(
            resp.headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|h| h.to_str().ok()),
        );
        let body = resp.text().unwrap_or_default();
        Ok(GraphResponse { status, retry_after, body })
    }

    fn get_bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        let token = self.bearer_token()?;
        let client = Self::client()?;
        let resp = client
            .get(url)
            .bearer_auth(&token)
            .send()
            .map_err(|e| format!("graph GET bytes {}: {e}", redact_url(url)))?;
        let status = resp.status();
        let bytes = resp.bytes().map_err(|e| format!("graph GET bytes: read body: {e}"))?;
        if !status.is_success() {
            let excerpt: String = String::from_utf8_lossy(&bytes).chars().take(200).collect();
            return Err(format!("graph GET bytes: HTTP {status}: {excerpt}"));
        }
        Ok(bytes.to_vec())
    }
}

/// A Graph URL for an error message with the message-id path segment
/// masked (ids are opaque and unhelpful in a log; keep only the shape).
fn redact_url(url: &str) -> String {
    // Everything before "/messages/" or "/mailFolders/" is safe shape.
    for anchor in ["/messages/", "/mailFolders/"] {
        if let Some(i) = url.find(anchor) {
            return format!("{}{anchor}<id>", &url[..i]);
        }
    }
    url.to_string()
}

// ─────────────────────────────────────────────────────────────────────
// Opaque ids (message + attachment blob tokens)
// ─────────────────────────────────────────────────────────────────────

/// The seam `email_id` for a Graph message: `graph:<message-id>`
/// (feeds `messages::encode_message_id(address, id)`).
fn encode_graph_email_id(graph_id: &str) -> String {
    format!("{GRAPH_ID_PREFIX}{graph_id}")
}

/// `graph:<id>` → `<id>`; `None` = not a Graph token (route masks it).
fn decode_graph_email_id(email_id: &str) -> Option<&str> {
    email_id.strip_prefix(GRAPH_ID_PREFIX)
}

/// Attachment blob token: `gatt_<b64url(msgId\nattId)>` — opaque + safe
/// (Graph ids carry URL-reserved bytes, so the pair is base64url'd, not
/// delimiter-joined). The bare `graph:<id>` message token means the RAW
/// MIME (`read --raw`).
fn encode_att_blob(msg_id: &str, att_id: &str) -> String {
    format!("gatt_{}", B64URL.encode(format!("{msg_id}\n{att_id}")))
}

fn decode_att_blob(token: &str) -> Option<(String, String)> {
    let raw = token.strip_prefix("gatt_")?;
    let bytes = B64URL.decode(raw).ok()?;
    let s = String::from_utf8(bytes).ok()?;
    let (msg, att) = s.split_once('\n')?;
    if msg.is_empty() || att.is_empty() {
        return None;
    }
    Some((msg.to_string(), att.to_string()))
}

/// Percent-encode one opaque id into a URL PATH segment (⚠ LIVE-BOX #2 —
/// Graph message ids are opaque and can carry `/`, `+`, `=`). Reuses the
/// OAuth `form_encode` unreserved set (encodes space as `%20`), which is
/// a safe superset for a path segment.
pub(crate) fn path_encode(id: &str) -> String {
    form_encode(id)
}

// ─────────────────────────────────────────────────────────────────────
// URL / query building (pure — fixture-tested)
// ─────────────────────────────────────────────────────────────────────

/// unix secs → the Graph `$filter` datetime literal (`…Z`, second
/// precision).
fn unix_to_graph_iso(secs: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Assemble `base?k1=enc(v1)&k2=enc(v2)` (keys literal so `$filter` reads
/// as `$filter`, values percent-encoded).
pub(crate) fn with_query(base: &str, pairs: &[(&str, String)]) -> String {
    if pairs.is_empty() {
        return base.to_string();
    }
    let q = pairs
        .iter()
        .map(|(k, v)| format!("{k}={}", form_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{base}?{q}")
}

/// Map a [`ListFilter`] to Graph OData query pairs (⚠ LIVE-BOX #1). Two
/// mutually-exclusive shapes because Graph FORBIDS combining `$search`
/// with `$filter`/`$orderby`:
///   * `--query` set → `$search="…"` ONLY (no `$orderby`, no `$filter`);
///     Graph ranks by relevance, the route's `summary_matches` re-check
///     keeps the semantics honest.
///   * otherwise → `$orderby=receivedDateTime desc` + an AND-joined
///     `$filter` from `--unread` (`isRead eq false`) + `--since`/`--before`
///     (`receivedDateTime ge/lt …`).
/// Always: `$top` (limit), `$skip` (offset when > 0), `$select`.
pub fn build_list_query(filter: &ListFilter, limit: usize) -> Vec<(&'static str, String)> {
    let mut pairs: Vec<(&'static str, String)> = Vec::new();

    let search = filter.query.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(q) = search {
        // $search cannot coexist with $orderby/$filter (Graph rejects it).
        // A quote or a backslash would end or escape the quoted phrase.
        pairs.push(("$search", format!("\"{}\"", q.replace(['"', '\\'], " "))));
    } else {
        pairs.push(("$orderby", "receivedDateTime desc".to_string()));
        let mut clauses: Vec<String> = Vec::new();
        if filter.unread_only {
            clauses.push("isRead eq false".to_string());
        }
        // The wait grace (`since_unix`) and the `--since` window collapse
        // to the tighter (later) lower bound — mirrors the JMAP/IMAP maps.
        if let Some(after) = filter.since_unix.into_iter().chain(filter.after_unix).max() {
            clauses.push(format!("receivedDateTime ge {}", unix_to_graph_iso(after)));
        }
        if let Some(before) = filter.before_unix {
            clauses.push(format!("receivedDateTime lt {}", unix_to_graph_iso(before)));
        }
        if !clauses.is_empty() {
            pairs.push(("$filter", clauses.join(" and ")));
        }
    }

    pairs.push(("$top", limit.to_string()));
    if filter.offset > 0 {
        pairs.push(("$skip", filter.offset.to_string()));
    }
    pairs.push(("$select", SUMMARY_SELECT.to_string()));
    pairs
}

/// The well-known Graph mailFolder id for a folder name/alias, or `None`
/// for an arbitrary user folder (resolved by displayName lookup). Case-
/// insensitive; covers the prd §5b set + common human spellings.
fn well_known_folder(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "inbox" => Some("inbox"),
        "junk" | "junkemail" | "junk email" | "junk e-mail" | "spam" => Some("junkemail"),
        "archive" | "archives" => Some("archive"),
        "deleteditems" | "deleted items" | "deleted" | "trash" => Some("deleteditems"),
        "drafts" => Some("drafts"),
        "sentitems" | "sent items" | "sent" => Some("sentitems"),
        _ => None,
    }
}

/// The well-known mailFolder id a LIST or move can name without a
/// lookup: Inbox → `inbox`, Junk → `junkemail`, a Named well-known name
/// → its id. `None` = a folder the person made, which Graph knows only by
/// its id ([`GraphBackend::resolve_folder_id`] looks it up; a display name
/// in the URL is "Id is malformed").
fn well_known_id(folder: &MailFolder) -> Option<&'static str> {
    match folder {
        MailFolder::Inbox => Some("inbox"),
        MailFolder::Junk => Some("junkemail"),
        MailFolder::Named(name) => well_known_folder(name),
        MailFolder::All => None,
    }
}

/// One mail folder of the tree: its id, its display name and its path
/// from the top (`Inbox/Quotes`, display names joined by `/`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct GraphFolder {
    id: String,
    name: String,
    path: String,
}

/// The folder tree reads at most this many folders…
const FOLDER_TREE_MAX: usize = 1000;
/// …this many levels (the top is level 1)…
const FOLDER_TREE_DEPTH: usize = 10;
/// …and this many pages (requests) in all, so a reply that keeps sending
/// a next link can't keep K5 asking.
const FOLDER_TREE_PAGES: usize = 200;

/// The folder tree as read: every folder K5 saw, and why the list is
/// short when it is (`None` = every folder of the mailbox was read). A
/// short list never stands in for the whole: a name found in it may not
/// be the only folder by that name ([`match_folder`] refuses it).
#[derive(Debug, Default)]
struct FolderTree {
    folders: Vec<GraphFolder>,
    incomplete: Option<String>,
}

impl FolderTree {
    /// Keep the first reason the list is short.
    fn short(&mut self, why: impl Into<String>) {
        if self.incomplete.is_none() {
            self.incomplete = Some(why.into());
        }
    }
}

/// A next link Graph sent may be followed only when it is on the Graph
/// base itself: same scheme, host (any case) and port, under its path.
/// Anything else (another host, userinfo, a bad URL) is not followed.
fn on_graph_base(link: &str, base: &str) -> bool {
    let (Ok(l), Ok(b)) = (url::Url::parse(link), url::Url::parse(base)) else {
        return false;
    };
    l.scheme() == b.scheme()
        && l.username().is_empty()
        && l.password().is_none()
        && l.host_str().map(str::to_ascii_lowercase) == b.host_str().map(str::to_ascii_lowercase)
        && l.port_or_known_default() == b.port_or_known_default()
        && l.path().starts_with(&format!("{}/", b.path().trim_end_matches('/')))
}
/// `$select` for a folder page: enough to resolve and to walk down.
const FOLDER_SELECT: &str = "id,displayName,childFolderCount";

/// Two folder names are the same: exact, any case (Unicode lowercase,
/// so a non-ASCII name matches too).
fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// A typed path, tidied: segments trimmed, empty ones dropped (`" Inbox /
/// Quotes "` → `Inbox/Quotes`).
fn tidy_path(want: &str) -> String {
    want.split('/').map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/")
}

/// Resolve a typed folder name against the tree. Pure.
///
/// A folder id as is; else a path with a `/` matches whole paths (exact,
/// or with the spaces around each `/` tidied on both sides): `Inbox/Quotes`,
/// or `/Quotes` for the top-level folder (a leading `/` anchors at the
/// top). A name without a `/` (`Quotes`) matches display names at any
/// level, any case. One match → its index; two or more →
/// [`ListError::Usage`] naming each by path (the person picks one); none →
/// [`ListError::UnknownFolder`] listing every path.
///
/// When the tree is short ([`FolderTree::incomplete`]) a name alone is
/// never trusted: a folder by that name may be among the ones not read,
/// so the answer is a usage error asking for the path (an id or a path
/// with a `/` is unique and still resolves).
fn match_folder(tree: &FolderTree, want: &str) -> Result<usize, ListError> {
    let f = &tree.folders;
    let typed = want.trim();
    if let Some(i) = f.iter().position(|x| x.id == typed) {
        return Ok(i);
    }
    let wanted = tidy_path(want);
    // A path names one folder (a leading `/` anchors at the top: `/Quotes`
    // is the top-level Quotes); a bare name may name several.
    let by_path_found = typed.contains('/');
    let hits: Vec<usize> = if by_path_found {
        (0..f.len())
            .filter(|&i| same_name(&f[i].path, typed) || same_name(&tidy_path(&f[i].path), &wanted))
            .collect()
    } else {
        (0..f.len()).filter(|&i| same_name(&f[i].name, typed) || same_name(&f[i].name, &wanted)).collect()
    };
    let paths = |hits: &[usize]| hits.iter().map(|&i| f[i].path.as_str()).collect::<Vec<_>>();
    // How to type a path back: a top-level folder anchored, `/Quotes`.
    let typeable = |p: &str| if p.contains('/') { p.to_string() } else { format!("/{p}") };
    match (hits.as_slice(), &tree.incomplete) {
        ([one], _) if by_path_found => Ok(*one),
        ([one], None) => Ok(*one),
        ([], None) => Err(ListError::UnknownFolder {
            requested: typed.to_string(),
            available: f.iter().map(|x| x.path.clone()).collect(),
        }),
        ([], Some(why)) => Err(ListError::Usage(format!(
            "no folder '{typed}' among the {} folders {PRODUCT_NAME} could read, and that list is not the whole mailbox ({why}). {}",
            f.len(),
            if by_path_found {
                "Check the path (folder list shows the folders that could be read).".to_string()
            } else {
                format!("Name the folder by its whole path, e.g. \"/{typed}\" or \"Inbox/{typed}\".")
            }
        ))),
        (some, Some(why)) if !by_path_found => Err(ListError::Usage(format!(
            "{PRODUCT_NAME} couldn't read every folder of this mailbox ({why}), so it can't tell that '{typed}' is the only \
             folder by that name (found: {}). Name it by its whole path, e.g. \"{}\".",
            paths(some).join(", "),
            typeable(paths(some)[0])
        ))),
        (many, _) => Err(ListError::Usage(format!(
            "more than one folder is named '{typed}': {} — name one by its path, e.g. \"{}\"",
            paths(many).join(", "),
            typeable(paths(many)[0])
        ))),
    }
}

// ─────────────────────────────────────────────────────────────────────
// Response parsing (pure — bodies are UNTRUSTED, never logged)
// ─────────────────────────────────────────────────────────────────────

/// One Graph `{emailAddress:{name,address}}` → [`MailAddr`] (`None` when
/// there is no usable address).
fn parse_recipient(v: &serde_json::Value) -> Option<MailAddr> {
    let ea = v.get("emailAddress")?;
    let email = ea.get("address").and_then(|s| s.as_str()).map(str::trim).filter(|s| !s.is_empty())?;
    Some(MailAddr {
        name: ea
            .get("name")
            .and_then(|s| s.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        email: email.to_string(),
    })
}

fn parse_recipient_list(v: &serde_json::Value) -> Vec<MailAddr> {
    v.as_array()
        .map(|a| a.iter().filter_map(parse_recipient).collect())
        .unwrap_or_default()
}

/// One message resource → [`EmailSummary`] (envelope only). `None` when
/// the object has no `id` (malformed — skipped, never a panic).
fn summary_from_message(m: &serde_json::Value) -> Option<EmailSummary> {
    let id = m.get("id").and_then(|s| s.as_str())?;
    let from = m.get("from").map(parse_recipient).and_then(|o| o).into_iter().collect();
    Some(EmailSummary {
        id: encode_graph_email_id(id),
        thread_id: m.get("conversationId").and_then(|s| s.as_str()).map(str::to_string),
        from,
        to: m.get("toRecipients").map(parse_recipient_list).unwrap_or_default(),
        subject: m.get("subject").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
        received_at: normalize_received(m.get("receivedDateTime").and_then(|s| s.as_str())),
        unread: !m.get("isRead").and_then(|b| b.as_bool()).unwrap_or(false),
        has_attachment: m.get("hasAttachments").and_then(|b| b.as_bool()).unwrap_or(false),
        // Only the every-folder search selects `parentFolderId`; the
        // backend turns the id into the folder's path.
        folder: m.get("parentFolderId").and_then(|s| s.as_str()).map(str::to_string),
    })
}

/// Graph `receivedDateTime` is already RFC 3339 (`…Z`); normalize
/// defensively so the route's date sort/compare always sees a `Z` form.
fn normalize_received(s: Option<&str>) -> String {
    match s.map(str::trim).filter(|s| !s.is_empty()) {
        Some(iso) => {
            let unix = iso_to_unix(iso);
            if unix == 0 {
                iso.to_string()
            } else {
                unix_to_graph_iso(unix)
            }
        }
        None => String::new(),
    }
}

/// Parse the `value` array of a `…/messages` list into summaries.
pub fn parse_message_list(v: &serde_json::Value) -> Vec<EmailSummary> {
    v.get("value")
        .and_then(|a| a.as_array())
        .map(|a| a.iter().filter_map(summary_from_message).collect())
        .unwrap_or_default()
}

/// Parse a full message resource (+ optional already-fetched attachment
/// metadata) into [`EmailFull`]. Graph serves ONE body with a
/// `contentType` of `html`|`text`; the §8.1 shaping (markers, HTML-strip
/// fallback, auth verdicts) is applied ABOVE this by `shape_full_json`.
fn full_from_message(m: &serde_json::Value, attachments: Vec<AttachmentMeta>) -> Option<EmailFull> {
    let summary = summary_from_message(m)?;
    let (text, html) = match m.get("body") {
        Some(b) => {
            let content = b.get("content").and_then(|s| s.as_str()).unwrap_or("").to_string();
            match b.get("contentType").and_then(|s| s.as_str()).unwrap_or("text") {
                t if t.eq_ignore_ascii_case("html") => (None, Some(content)),
                _ => (Some(content), None),
            }
        }
        None => (None, None),
    };
    let auth_results = m
        .get("internetMessageHeaders")
        .and_then(|a| a.as_array())
        .map(|hs| {
            hs.iter()
                .filter(|h| {
                    h.get("name")
                        .and_then(|n| n.as_str())
                        .is_some_and(|n| n.eq_ignore_ascii_case("Authentication-Results"))
                })
                .filter_map(|h| h.get("value").and_then(|v| v.as_str()).map(str::to_string))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // The raw MIME blob is the message itself (`read --raw` → `/$value`).
    let raw_id = m.get("id").and_then(|s| s.as_str()).map(encode_graph_email_id);
    Some(EmailFull {
        summary,
        cc: m.get("ccRecipients").map(parse_recipient_list).unwrap_or_default(),
        bcc: m.get("bccRecipients").map(parse_recipient_list).unwrap_or_default(),
        blob_id: raw_id,
        text,
        html,
        attachments,
        auth_results,
    })
}

/// Parse a `…/attachments` list into [`AttachmentMeta`] (blob token
/// carries msg+attachment ids so `fetch_blob` can pull `/$value`).
fn parse_attachments(msg_id: &str, v: &serde_json::Value) -> Vec<AttachmentMeta> {
    v.get("value")
        .and_then(|a| a.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|att| {
                    let att_id = att.get("id").and_then(|s| s.as_str())?;
                    Some(AttachmentMeta {
                        blob_id: encode_att_blob(msg_id, att_id),
                        filename: att
                            .get("name")
                            .and_then(|s| s.as_str())
                            .map(str::to_string),
                        mime: att
                            .get("contentType")
                            .and_then(|s| s.as_str())
                            .unwrap_or("application/octet-stream")
                            .to_string(),
                        size: att.get("size").and_then(|n| n.as_u64()).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

// ─────────────────────────────────────────────────────────────────────
// The backend
// ─────────────────────────────────────────────────────────────────────

/// [`ReadBackend`] + [`ManageBackend`] over Microsoft Graph — the §17.5
/// seam's `graph` variant. `account_id` (the backend handle) is the
/// `mail_external_inboxes.id`; all Graph calls address `/me/*` (the token
/// IS the mailbox owner), so the handle is only a sanity check.
pub struct GraphBackend {
    inbox: MailExternalInbox,
    http: Arc<dyn GraphHttp>,
    /// Injected sleeper for the 429 back-off (production: real sleep;
    /// tests: a no-op recorder) so the suite never parks on `Retry-After`.
    sleep: Box<dyn Fn(Duration) + Send + Sync>,
}

impl GraphBackend {
    pub fn new(inbox: MailExternalInbox, http: Arc<dyn GraphHttp>) -> Self {
        Self { inbox, http, sleep: Box::new(|d| std::thread::sleep(d)) }
    }

    #[cfg(test)]
    fn with_sleep(
        inbox: MailExternalInbox,
        http: Arc<dyn GraphHttp>,
        sleep: Box<dyn Fn(Duration) + Send + Sync>,
    ) -> Self {
        Self { inbox, http, sleep }
    }

    fn check_handle(&self, account_id: &str) -> Result<(), String> {
        if account_id == self.inbox.id {
            Ok(())
        } else {
            Err("graph backend called with a foreign mailbox handle".to_string())
        }
    }

    /// One authed request WITH bounded 429 back-off (⚠ LIVE-BOX #3):
    /// honor `Retry-After` (capped), retry up to [`MAX_THROTTLE_RETRIES`],
    /// then surface the throttle as an engine error rather than hang.
    fn send(
        &self,
        method: GraphMethod,
        url: &str,
        body: Option<&serde_json::Value>,
    ) -> Result<GraphResponse, String> {
        let mut attempt = 0u32;
        loop {
            let resp = self.http.send(method, url, body)?;
            if resp.status == 429 && attempt < MAX_THROTTLE_RETRIES {
                let secs = resp.retry_after.unwrap_or(1).min(RETRY_AFTER_CAP_SECS);
                (self.sleep)(Duration::from_secs(secs));
                attempt += 1;
                continue;
            }
            return Ok(resp);
        }
    }

    /// JSON body of a 2xx reply; `Ok(None)` on 404 (the route masks it);
    /// any other non-2xx is a loud engine error carrying only Graph's own
    /// error text (a short excerpt — never a token, which never rides a
    /// response anyway).
    fn json_ok(&self, resp: GraphResponse, what: &str) -> Result<Option<serde_json::Value>, String> {
        if resp.status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&resp.status) {
            let excerpt: String = graph_error_excerpt(&resp.body);
            return Err(format!("graph {what}: HTTP {}: {excerpt}", resp.status));
        }
        if resp.body.trim().is_empty() {
            return Ok(Some(serde_json::Value::Null));
        }
        serde_json::from_str(&resp.body)
            // Never echo the body on a parse failure — it is untrusted
            // content (and, defensively, never a token surface).
            .map(Some)
            .map_err(|_| format!("graph {what}: unparseable JSON reply (HTTP {})", resp.status))
    }

    fn url(path: &str) -> String {
        format!("{}{path}", graph_base())
    }

    /// GET a full message + (when present) its attachment metadata.
    /// Mail watcher: `(Message-ID, Authentication-Results, Auto-Submitted)`.
    /// A read; never sets `isRead`.
    pub fn watch_fields(&self, account_id: &str, email_id: &str) -> Result<Option<(String, Vec<String>, bool)>, String> {
        self.check_handle(account_id)?;
        let Some(graph_id) = decode_graph_email_id(email_id) else {
            return Ok(None);
        };
        let base = Self::url(&format!("/me/messages/{}", path_encode(graph_id)));
        let url = with_query(&base, &[("$select", "internetMessageId,internetMessageHeaders".to_string())]);
        let resp = self.send(GraphMethod::Get, &url, None)?;
        let Some(m) = self.json_ok(resp, "read message headers")? else {
            return Ok(None);
        };
        let headers = m.get("internetMessageHeaders").and_then(|a| a.as_array()).cloned().unwrap_or_default();
        let value_of = |wanted: &str| -> Vec<String> {
            headers
                .iter()
                .filter(|h| h.get("name").and_then(|n| n.as_str()).is_some_and(|n| n.eq_ignore_ascii_case(wanted)))
                .filter_map(|h| h.get("value").and_then(|v| v.as_str()).map(str::to_string))
                .collect()
        };
        let auto = value_of("Auto-Submitted").iter().any(|v| v.trim().to_ascii_lowercase().starts_with("auto-"));
        let message_id = m.get("internetMessageId").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        Ok(Some((message_id, value_of("Authentication-Results"), auto)))
    }

    fn fetch_message(&self, graph_id: &str) -> Result<Option<EmailFull>, String> {
        let base = Self::url(&format!("/me/messages/{}", path_encode(graph_id)));
        let url = with_query(&base, &[("$select", FULL_SELECT.to_string())]);
        let resp = self.send(GraphMethod::Get, &url, None)?;
        let Some(m) = self.json_ok(resp, "read message")? else {
            return Ok(None);
        };
        let attachments = if m.get("hasAttachments").and_then(|b| b.as_bool()).unwrap_or(false) {
            self.fetch_attachment_meta(graph_id)?
        } else {
            Vec::new()
        };
        Ok(full_from_message(&m, attachments))
    }

    fn fetch_attachment_meta(&self, graph_id: &str) -> Result<Vec<AttachmentMeta>, String> {
        let base = Self::url(&format!("/me/messages/{}/attachments", path_encode(graph_id)));
        let url = with_query(&base, &[("$select", "id,name,contentType,size".to_string())]);
        let resp = self.send(GraphMethod::Get, &url, None)?;
        match self.json_ok(resp, "list attachments")? {
            Some(v) => Ok(parse_attachments(graph_id, &v)),
            None => Ok(Vec::new()),
        }
    }

    /// Resolve a [`MailFolder`] to the Graph folder id to put in a URL or a
    /// move, and a label for it: a well-known name passes straight through
    /// (no lookup); any other is found in the folder tree by path or name
    /// ([`match_folder`]: an unknown one lists every folder, a name two
    /// folders share asks for the path).
    fn resolve_folder_id(&self, folder: &MailFolder) -> Result<(String, String), ListError> {
        if let Some(id) = well_known_id(folder) {
            return Ok((id.to_string(), id.to_string()));
        }
        let MailFolder::Named(name) = folder else {
            // `All` (every folder) is a search, never one folder to read
            // or move to.
            return Err(ListError::Usage("a message moves to one folder, not every folder".to_string()));
        };
        let tree = self.folder_tree()?;
        let i = match_folder(&tree, name)?;
        Ok((tree.folders[i].id.clone(), tree.folders[i].path.clone()))
    }

    /// Every mail folder, nested ones too, parents before their children
    /// in Graph's order: `GET /me/mailFolders`, then each folder's
    /// `childFolders` when it has any, following `@odata.nextLink` (only on
    /// the Graph base: a reply never steers K5 to another host). At most
    /// [`FOLDER_TREE_MAX`] folders and [`FOLDER_TREE_DEPTH`] levels.
    /// A page Graph refuses (404 on a child list), a page that isn't a
    /// folder list, a folder without an id or name, a next link that
    /// isn't on the Graph base or was seen before, and the limits all
    /// leave the list short ([`FolderTree::incomplete`]), never an error
    /// of their own; a transport or other HTTP error is one.
    fn folder_tree(&self) -> Result<FolderTree, ListError> {
        let mut tree = FolderTree::default();
        let mut seen = std::collections::HashSet::new();
        self.collect_folders(&Self::url("/me/mailFolders"), "", 1, &mut tree, &mut seen)?;
        Ok(tree)
    }

    /// The every-folder search (`MailFolder::All`): `/me/messages` spans
    /// every folder of the mailbox. `parentFolderId` rides the `$select`,
    /// and each summary's folder becomes its path from the folder tree
    /// (read once, only when something was found).
    fn search_every_folder(&self, filter: &ListFilter, limit: usize) -> Result<Vec<EmailSummary>, ListError> {
        let mut pairs = build_list_query(filter, limit);
        for (k, v) in pairs.iter_mut() {
            if *k == "$select" {
                v.push_str(",parentFolderId");
            }
        }
        let url = with_query(&Self::url("/me/messages"), &pairs);
        let resp = self.send(GraphMethod::Get, &url, None).map_err(ListError::Engine)?;
        // A 404 here is a failed search, never "nothing found".
        let v = self
            .json_ok(resp, "search messages")
            .map_err(ListError::Engine)?
            .ok_or_else(|| ListError::Engine("graph search messages: HTTP 404 (Microsoft 365 answered not found)".to_string()))?;
        let mut out = parse_message_list(&v);
        if out.is_empty() {
            return Ok(out);
        }
        // Every result names its folder; one K5 can't find says so.
        let tree = self.folder_tree()?;
        for s in &mut out {
            let found = s.folder.take().and_then(|id| tree.folders.iter().find(|f| f.id == id).map(|f| f.path.clone()));
            s.folder = Some(found.unwrap_or_else(|| crate::mail::email_summary::FOLDER_NOT_FOUND.to_string()));
        }
        Ok(out)
    }

    fn collect_folders(
        &self,
        first: &str,
        parent: &str,
        depth: usize,
        tree: &mut FolderTree,
        seen: &mut std::collections::HashSet<String>,
    ) -> Result<(), ListError> {
        let pairs = [("$top", "100".to_string()), ("$select", FOLDER_SELECT.to_string())];
        let mut next = Some(with_query(first, &pairs));
        while let Some(url) = next.take() {
            if tree.folders.len() >= FOLDER_TREE_MAX {
                tree.short(format!("more than {FOLDER_TREE_MAX} folders"));
                return Ok(());
            }
            // `seen` holds every page asked for: a page asked again is a
            // loop, and its size caps the requests.
            if seen.len() >= FOLDER_TREE_PAGES {
                tree.short(format!("more than {FOLDER_TREE_PAGES} pages of folders"));
                return Ok(());
            }
            if !seen.insert(url.clone()) {
                tree.short("Microsoft 365 sent the same next page twice");
                return Ok(());
            }
            let resp = self.send(GraphMethod::Get, &url, None).map_err(ListError::Engine)?;
            let Some(v) = self.json_ok(resp, "list folders").map_err(ListError::Engine)? else {
                tree.short(if parent.is_empty() {
                    "the folder list answered not found".to_string()
                } else {
                    format!("the folders inside '{parent}' answered not found")
                });
                return Ok(());
            };
            let Some(page) = v.get("value").and_then(|a| a.as_array()) else {
                tree.short("a page of folders had no folder list");
                return Ok(());
            };
            for f in page {
                if tree.folders.len() >= FOLDER_TREE_MAX {
                    tree.short(format!("more than {FOLDER_TREE_MAX} folders"));
                    return Ok(());
                }
                let (Some(id), Some(name)) = (
                    f.get("id").and_then(|s| s.as_str()).filter(|s| !s.is_empty()),
                    f.get("displayName").and_then(|s| s.as_str()).filter(|s| !s.trim().is_empty()),
                ) else {
                    tree.short("a folder came without an id or a name");
                    continue;
                };
                if tree.folders.iter().any(|x| x.id == id) {
                    tree.short("a folder came twice");
                    continue;
                }
                let path = if parent.is_empty() { name.to_string() } else { format!("{parent}/{name}") };
                tree.folders.push(GraphFolder { id: id.to_string(), name: name.to_string(), path: path.clone() });
                let kids = f.get("childFolderCount").and_then(|n| n.as_u64()).unwrap_or(0);
                if kids > 0 {
                    if depth < FOLDER_TREE_DEPTH {
                        let child = Self::url(&format!("/me/mailFolders/{}/childFolders", path_encode(id)));
                        self.collect_folders(&child, &path, depth + 1, tree, seen)?;
                    } else {
                        tree.short(format!("folders nested deeper than {FOLDER_TREE_DEPTH} levels"));
                    }
                }
            }
            if let Some(link) = v.get("@odata.nextLink").and_then(|s| s.as_str()) {
                if on_graph_base(link, &graph_base()) {
                    next = Some(link.to_string());
                } else {
                    tree.short("a next page of folders was not on Microsoft Graph and was not followed");
                }
            }
        }
        Ok(())
    }

    /// The shared move implementation (move/archive/trash). `dest_id` is a
    /// well-known id or a resolved folder id; the outcome carries a
    /// human-facing label. NEVER an HTTP DELETE.
    ///
    /// A 404 is never a success, and the move is never sent again: when
    /// the destination was a folder the person named (`typed`) and the
    /// folder list no longer has it, the folder is gone (the uniform
    /// unknown-folder error, naming it as typed); otherwise the message is
    /// ([`ListError::NotFound`]).
    fn move_to(
        &self,
        graph_id: &str,
        dest_id: &str,
        label: &str,
        typed: Option<&str>,
    ) -> Result<ManageOutcome, ListError> {
        let url = Self::url(&format!("/me/messages/{}/move", path_encode(graph_id)));
        let body = serde_json::json!({ "destinationId": dest_id });
        let resp = self.send(GraphMethod::Post, &url, Some(&body)).map_err(ListError::Engine)?;
        if self.json_ok(resp, "move message").map_err(ListError::Engine)?.is_none() {
            if let Some(typed) = typed {
                let tree = self.folder_tree()?;
                if !tree.folders.iter().any(|f| f.id == dest_id) {
                    return Err(ListError::UnknownFolder {
                        requested: typed.trim().to_string(),
                        available: tree.folders.into_iter().map(|f| f.path).collect(),
                    });
                }
            }
            return Err(ListError::NotFound(format!(
                "nothing was moved: Microsoft 365 has no such message any more (moved or deleted), or no folder '{label}'"
            )));
        }
        Ok(ManageOutcome { folder: Some(label.to_string()), ..Default::default() })
    }

    /// PATCH `isRead` and/or `flag` on a message.
    fn patch_flags(&self, graph_id: &str, read: Option<bool>, flagged: Option<bool>) -> Result<(), String> {
        let mut patch = serde_json::Map::new();
        if let Some(r) = read {
            patch.insert("isRead".to_string(), serde_json::json!(r));
        }
        if let Some(f) = flagged {
            // Graph's flag is a followupFlag object: flagged | notFlagged.
            patch.insert(
                "flag".to_string(),
                serde_json::json!({ "flagStatus": if f { "flagged" } else { "notFlagged" } }),
            );
        }
        if patch.is_empty() {
            return Ok(());
        }
        let url = Self::url(&format!("/me/messages/{}", path_encode(graph_id)));
        let body = serde_json::Value::Object(patch);
        let resp = self.send(GraphMethod::Patch, &url, Some(&body))?;
        self.json_ok(resp, "patch message")?;
        Ok(())
    }

    /// DRAFT a reply (prd §5b): `POST …/createReply` → a draft in the
    /// account's Drafts, then `PATCH` its body with the agent's text.
    /// NEVER `/send` — the user reviews + sends from their own client
    /// (the exact draft-only model as the IMAP/local backends).
    ///
    /// O4 wires this into the `draft` route (`routes_external::handle_draft`
    /// dispatches Graph rows here; IMAP rows keep the `external::
    /// save_reply_draft` APPEND path), so the Graph backend satisfies the
    /// full seam surface.
    pub fn save_reply_draft(&self, account_id: &str, email_id: &str, body: &str) -> Result<String, String> {
        self.save_reply_draft_with(account_id, email_id, body, &[], false, &[], &[], &[]).map_err(|e| e.to_string())
    }

    /// [`Self::save_reply_draft`] with attachments (MCS2): createReply →
    /// PATCH the body → one POST per attachment onto the draft. NEVER
    /// `/send`. `to` / `cc` / `bcc` are the reply's planned recipients
    /// (`--reply-all`, `--cc`, `--bcc`); Graph picks the locked recipient
    /// itself, so `to` only adds people beyond it.
    #[allow(clippy::too_many_arguments)]
    /// `replace_to`: `to` is the draft's whole To (a draft's `--to`, or a
    /// reply to this inbox's own sent message), overwriting the recipient
    /// `createReply` chose; otherwise `to` adds to it.
    #[allow(clippy::too_many_arguments)]
    pub fn save_reply_draft_with(
        &self,
        account_id: &str,
        email_id: &str,
        body: &str,
        to: &[String],
        replace_to: bool,
        cc: &[String],
        bcc: &[String],
        attachments: &[GraphAttachment],
    ) -> Result<String, GraphSendError> {
        self.check_handle(account_id).map_err(GraphSendError::Engine)?;
        check_inline_attachments(attachments, 0)?;
        let draft = self.create_reply(email_id)?;
        let mut patch = serde_json::json!({ "body": { "contentType": "text", "content": body } });
        let locked: &[String] = if replace_to && !to.is_empty() { &[] } else { &draft.to };
        add_reply_recipients(&mut patch, locked, to, cc, bcc);
        if replace_to && !to.is_empty() {
            patch["toRecipients"] = serde_json::json!(recipients_json(to));
        }
        self.patch_message(&draft.id, &patch)?;
        self.attach_all(&draft.id, attachments)?;
        Ok("Drafts".to_string())
    }

    /// MCS2: a brand-new (compose) DRAFT in the account's Drafts folder —
    /// `POST /me/messages`, then one POST per attachment. NEVER `/send`.
    #[allow(clippy::too_many_arguments)]
    pub fn save_compose_draft(
        &self,
        account_id: &str,
        to: &[String],
        cc: &[String],
        bcc: &[String],
        subject: &str,
        body: &str,
        attachments: &[GraphAttachment],
    ) -> Result<String, GraphSendError> {
        self.check_handle(account_id).map_err(GraphSendError::Engine)?;
        check_inline_attachments(attachments, 0)?;
        let mut msg = serde_json::json!({
            "subject": subject,
            "body": { "contentType": "text", "content": body },
            "toRecipients": recipients_json(to),
        });
        if !cc.is_empty() {
            msg["ccRecipients"] = serde_json::json!(recipients_json(cc));
        }
        if !bcc.is_empty() {
            msg["bccRecipients"] = serde_json::json!(recipients_json(bcc));
        }
        let url = Self::url("/me/messages");
        let resp = self.send(GraphMethod::Post, &url, Some(&msg)).map_err(GraphSendError::Engine)?;
        let draft = self
            .json_ok(resp, "create draft")
            .map_err(GraphSendError::Engine)?
            .ok_or_else(|| GraphSendError::Engine("graph create draft: 404".to_string()))?;
        let draft_id = draft
            .get("id")
            .and_then(|s| s.as_str())
            .ok_or_else(|| GraphSendError::Engine("create draft reply carried no id".to_string()))?
            .to_string();
        self.attach_all(&draft_id, attachments)?;
        Ok("Drafts".to_string())
    }

    /// MCS2 SEND (PRD §3.3): `POST /me/sendMail` with `saveToSentItems:
    /// true`. Blind copies ride `bccRecipients` (Exchange keeps them off
    /// the delivered headers, like the SMTP envelope). Attachments go
    /// inline (≤ 3 MB each, ≤ 4 MB request). Graph answers 202 Accepted —
    /// accepted for delivery, never "delivered".
    #[allow(clippy::too_many_arguments)]
    pub fn send_mail(
        &self,
        account_id: &str,
        to: &[String],
        cc: &[String],
        bcc: &[String],
        subject: &str,
        body: &str,
        attachments: &[GraphAttachment],
    ) -> Result<GraphReceipt, GraphSendError> {
        self.check_handle(account_id).map_err(GraphSendError::Engine)?;
        if to.is_empty() {
            return Err(GraphSendError::Engine("a message needs at least one recipient".to_string()));
        }
        check_inline_attachments(attachments, body.len() + subject.len())?;
        let mut message = serde_json::json!({
            "subject": subject,
            "body": { "contentType": "text", "content": body },
            "toRecipients": recipients_json(to),
        });
        if !cc.is_empty() {
            message["ccRecipients"] = serde_json::json!(recipients_json(cc));
        }
        if !bcc.is_empty() {
            message["bccRecipients"] = serde_json::json!(recipients_json(bcc));
        }
        if !attachments.is_empty() {
            message["attachments"] =
                serde_json::Value::Array(attachments.iter().map(file_attachment_json).collect());
        }
        let payload = serde_json::json!({ "message": message, "saveToSentItems": true });
        let url = Self::url("/me/sendMail");
        let resp = self.send(GraphMethod::Post, &url, Some(&payload)).map_err(GraphSendError::Engine)?;
        self.expect_accepted(resp, "sendMail")?;
        Ok(GraphReceipt {
            to: to.to_vec(),
            cc: cc.to_vec(),
            subject: subject.to_string(),
            attachments: attachments.iter().map(|a| a.filename.to_string()).collect(),
        })
    }

    /// MCS2 REPLY (PRD §3.3): `createReply` (Graph locks the recipient to
    /// the original sender and threads it) → PATCH the body (+ the planned
    /// extra To / Cc of `--reply-all` and `--cc`, + blind copies) →
    /// attachments → `POST …/send`. Returns who it went to.
    #[allow(clippy::too_many_arguments)]
    pub fn send_reply(
        &self,
        account_id: &str,
        email_id: &str,
        body: &str,
        to: &[String],
        cc: &[String],
        bcc: &[String],
        attachments: &[GraphAttachment],
    ) -> Result<GraphReceipt, GraphSendError> {
        self.check_handle(account_id).map_err(GraphSendError::Engine)?;
        check_inline_attachments(attachments, body.len())?;
        let draft = self.create_reply(email_id)?;
        if draft.to.is_empty() {
            return Err(GraphSendError::Engine(
                "the source message has no sender address to reply to".to_string(),
            ));
        }
        let mut patch = serde_json::json!({ "body": { "contentType": "text", "content": body } });
        let (to_all, cc_all) = add_reply_recipients(&mut patch, &draft.to, to, cc, bcc);
        self.patch_message(&draft.id, &patch)?;
        self.attach_all(&draft.id, attachments)?;
        let url = Self::url(&format!("/me/messages/{}/send", path_encode(&draft.id)));
        let resp = self.send(GraphMethod::Post, &url, None).map_err(GraphSendError::Engine)?;
        self.expect_accepted(resp, "send reply")?;
        Ok(GraphReceipt {
            to: to_all,
            cc: cc_all,
            subject: draft.subject,
            attachments: attachments.iter().map(|a| a.filename.to_string()).collect(),
        })
    }

    /// Who a reply to `email_id` would go to and its subject — read from
    /// the source message (the approval queue shows it before anything is
    /// sent). `None` = no such message (masked by the caller).
    pub fn reply_preview(&self, account_id: &str, email_id: &str) -> Result<Option<(String, String)>, String> {
        self.check_handle(account_id)?;
        let Some(full) = self.fetch_full(account_id, email_id)? else {
            return Ok(None);
        };
        let Some(sender) = full.summary.from.first().map(|a| a.email.clone()) else {
            return Err("the source message has no sender address to reply to".to_string());
        };
        Ok(Some((sender, crate::mail::send::reply_subject(&full.summary.subject))))
    }

    /// [`Self::reply_preview`] plus the source's To and Cc (`--reply-all`).
    pub fn reply_parties(
        &self,
        account_id: &str,
        email_id: &str,
    ) -> Result<Option<crate::mail::reply_all::SourceParties>, String> {
        self.check_handle(account_id)?;
        let Some(full) = self.fetch_full(account_id, email_id)? else {
            return Ok(None);
        };
        let Some(sender) = full.summary.from.first().cloned() else {
            return Err("the source message has no sender address to reply to".to_string());
        };
        let on_original =
            crate::mail::reply_all::addresses_of(&[&full.summary.from, &full.summary.to, &full.cc]);
        Ok(Some(crate::mail::reply_all::SourceParties {
            primary: sender,
            subject: crate::mail::send::reply_subject(&full.summary.subject),
            to: full.summary.to,
            cc: full.cc,
            on_original,
        }))
    }

    /// `POST …/createReply` → the new draft's id, recipients and subject.
    fn create_reply(&self, email_id: &str) -> Result<ReplyDraft, GraphSendError> {
        let Some(graph_id) = decode_graph_email_id(email_id) else {
            return Err(GraphSendError::NotFound(format!("malformed graph message token '{email_id}'")));
        };
        // createReply lands a draft (In-Reply-To/References set by Graph).
        let reply_url = Self::url(&format!("/me/messages/{}/createReply", path_encode(graph_id)));
        let resp = self.send(GraphMethod::Post, &reply_url, None).map_err(GraphSendError::Engine)?;
        let draft = self
            .json_ok(resp, "create reply draft")
            .map_err(GraphSendError::Engine)?
            .ok_or_else(|| {
                GraphSendError::NotFound("the source message is no longer on the server".to_string())
            })?;
        let id = draft
            .get("id")
            .and_then(|s| s.as_str())
            .ok_or_else(|| GraphSendError::Engine("createReply reply carried no draft id".to_string()))?
            .to_string();
        let to = draft
            .get("toRecipients")
            .map(parse_recipient_list)
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.email)
            .collect();
        let subject = draft.get("subject").and_then(|s| s.as_str()).unwrap_or_default().to_string();
        Ok(ReplyDraft { id, to, subject })
    }

    fn patch_message(&self, id: &str, patch: &serde_json::Value) -> Result<(), GraphSendError> {
        let url = Self::url(&format!("/me/messages/{}", path_encode(id)));
        let resp = self.send(GraphMethod::Patch, &url, Some(patch)).map_err(GraphSendError::Engine)?;
        self.json_ok(resp, "patch draft").map_err(GraphSendError::Engine)?;
        Ok(())
    }

    /// One `POST …/attachments` per file (each ≤ 3 MB, checked by the
    /// caller first).
    fn attach_all(&self, draft_id: &str, attachments: &[GraphAttachment]) -> Result<(), GraphSendError> {
        for a in attachments {
            let url = Self::url(&format!("/me/messages/{}/attachments", path_encode(draft_id)));
            let resp = self
                .send(GraphMethod::Post, &url, Some(&file_attachment_json(a)))
                .map_err(GraphSendError::Engine)?;
            if resp.status == 413 {
                return Err(GraphSendError::TooLarge(format!(
                    "Microsoft refused attachment '{}' as too large",
                    a.filename
                )));
            }
            self.json_ok(resp, "add attachment").map_err(GraphSendError::Engine)?;
        }
        Ok(())
    }

    /// A send answers 202 Accepted with no body; anything else is an
    /// engine error carrying only Graph's own message.
    fn expect_accepted(&self, resp: GraphResponse, what: &str) -> Result<(), GraphSendError> {
        match resp.status {
            200..=299 => Ok(()),
            413 => Err(GraphSendError::TooLarge(format!(
                "Microsoft refused the {what} request as too large (max 4 MB)"
            ))),
            404 => Err(GraphSendError::NotFound(format!("graph {what}: not found"))),
            s => Err(GraphSendError::Engine(format!(
                "graph {what}: HTTP {s}: {}",
                graph_error_excerpt(&resp.body)
            ))),
        }
    }
}

/// Add a reply's planned recipients to its draft PATCH: To = the ones
/// `createReply` chose, then `to`'s others (no repeats, any case); Cc and
/// Bcc as given. Answers the reply's To and Cc. Nothing beyond the locked
/// recipient → the PATCH doesn't touch To (Graph's choice stands).
fn add_reply_recipients(
    patch: &mut serde_json::Value,
    locked: &[String],
    to: &[String],
    cc: &[String],
    bcc: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut to_all = locked.to_vec();
    for a in to {
        if !to_all.iter().any(|t| t.eq_ignore_ascii_case(a)) {
            to_all.push(a.clone());
        }
    }
    if to_all.len() > locked.len() {
        patch["toRecipients"] = serde_json::json!(recipients_json(&to_all));
    }
    let cc_all: Vec<String> =
        cc.iter().filter(|a| !to_all.iter().any(|t| t.eq_ignore_ascii_case(a))).cloned().collect();
    if !cc_all.is_empty() {
        patch["ccRecipients"] = serde_json::json!(recipients_json(&cc_all));
    }
    if !bcc.is_empty() {
        patch["bccRecipients"] = serde_json::json!(recipients_json(bcc));
    }
    (to_all, cc_all)
}

/// The draft `createReply` made.
struct ReplyDraft {
    id: String,
    to: Vec<String>,
    subject: String,
}

impl ReadBackend for GraphBackend {
    fn auth_authority(&self) -> crate::mail::messages::AuthAuthority {
        crate::mail::messages::AuthAuthority::Provider
    }
    fn list_inbox(
        &self,
        account_id: &str,
        filter: &ListFilter,
        limit: usize,
    ) -> Result<Vec<EmailSummary>, ListError> {
        self.check_handle(account_id)?;
        if filter.folder == MailFolder::All {
            return self.search_every_folder(filter, limit);
        }
        // A folder the person made is looked up by name (Graph takes only
        // its id); an unknown or shared name is the uniform teaching error.
        let (folder, _) = self.resolve_folder_id(&filter.folder)?;
        let base = Self::url(&format!("/me/mailFolders/{}/messages", path_encode(&folder)));
        let url = with_query(&base, &build_list_query(filter, limit));
        let resp = self.send(GraphMethod::Get, &url, None).map_err(ListError::Engine)?;
        match self.json_ok(resp, "list messages").map_err(ListError::Engine)? {
            // A one-folder read names no folder (a raw folder id never
            // rides it, whatever Graph sent).
            Some(v) => Ok(parse_message_list(&v).into_iter().map(|s| EmailSummary { folder: None, ..s }).collect()),
            None => {
                // 404: the folder went away since it was looked up (or a
                // well-known one this mailbox lacks). Teach with the real
                // folders, naming the folder as it was asked for.
                let available = self
                    .folder_tree()
                    .map(|t| t.folders.into_iter().map(|f| f.path).collect())
                    .unwrap_or_default();
                let requested = match &filter.folder {
                    MailFolder::Named(n) => n.trim().to_string(),
                    _ => folder,
                };
                Err(ListError::UnknownFolder { requested, available })
            }
        }
    }

    fn fetch_full(&self, account_id: &str, email_id: &str) -> Result<Option<EmailFull>, String> {
        self.check_handle(account_id)?;
        let Some(graph_id) = decode_graph_email_id(email_id) else {
            return Ok(None); // not a graph token = unknown message (masked)
        };
        self.fetch_message(graph_id)
    }

    fn mark_seen(&self, account_id: &str, email_id: &str) -> Result<(), String> {
        self.check_handle(account_id)?;
        let Some(graph_id) = decode_graph_email_id(email_id) else {
            return Err(format!("malformed graph message token '{email_id}'"));
        };
        self.patch_flags(graph_id, Some(true), None)
    }

    fn fetch_blob(
        &self,
        account_id: &str,
        blob_id: &str,
        _name: &str,
        _mime: &str,
    ) -> Result<Vec<u8>, String> {
        self.check_handle(account_id)?;
        // Attachment blob token → attachment `/$value` bytes.
        if let Some((msg_id, att_id)) = decode_att_blob(blob_id) {
            let url = Self::url(&format!(
                "/me/messages/{}/attachments/{}/$value",
                path_encode(&msg_id),
                path_encode(&att_id)
            ));
            return self.http.get_bytes(&url);
        }
        // Bare `graph:<id>` → the raw RFC 822 MIME (`read --raw`).
        if let Some(graph_id) = decode_graph_email_id(blob_id) {
            let url = Self::url(&format!("/me/messages/{}/$value", path_encode(graph_id)));
            return self.http.get_bytes(&url);
        }
        Err(format!("malformed graph blob id '{blob_id}'"))
    }
}

impl ManageBackend for GraphBackend {
    fn move_message(
        &self,
        account_id: &str,
        email_id: &str,
        dest: &MailFolder,
    ) -> Result<ManageOutcome, ListError> {
        self.check_handle(account_id)?;
        let graph_id = decode_graph_email_id(email_id)
            .ok_or_else(|| ListError::Engine(format!("malformed graph message token '{email_id}'")))?;
        let (dest_id, label) = self.resolve_folder_id(dest)?;
        // Only a folder the person made was looked up (a well-known one
        // keeps its own id).
        let typed = match dest {
            MailFolder::Named(n) if well_known_id(dest).is_none() => Some(n.as_str()),
            _ => None,
        };
        self.move_to(graph_id, &dest_id, &label, typed)
    }

    fn archive_message(&self, account_id: &str, email_id: &str) -> Result<ManageOutcome, ListError> {
        self.check_handle(account_id)?;
        let graph_id = decode_graph_email_id(email_id)
            .ok_or_else(|| ListError::Engine(format!("malformed graph message token '{email_id}'")))?;
        self.move_to(graph_id, "archive", "archive", None)
    }

    fn trash_message(&self, account_id: &str, email_id: &str) -> Result<ManageOutcome, ListError> {
        self.check_handle(account_id)?;
        let graph_id = decode_graph_email_id(email_id)
            .ok_or_else(|| ListError::Engine(format!("malformed graph message token '{email_id}'")))?;
        // DELETE = MOVE to Deleted Items. NEVER a hard DELETE /messages/{id}.
        self.move_to(graph_id, "deleteditems", "deleteditems", None)
    }

    fn set_flags(
        &self,
        account_id: &str,
        email_id: &str,
        read: Option<bool>,
        flagged: Option<bool>,
    ) -> Result<(), String> {
        self.check_handle(account_id)?;
        let Some(graph_id) = decode_graph_email_id(email_id) else {
            return Err(format!("malformed graph message token '{email_id}'"));
        };
        self.patch_flags(graph_id, read, flagged)
    }

    fn folder_create(&self, account_id: &str, name: &str) -> Result<(), String> {
        self.check_handle(account_id)?;
        let url = Self::url("/me/mailFolders");
        let body = serde_json::json!({ "displayName": name });
        let resp = self.send(GraphMethod::Post, &url, Some(&body))?;
        self.json_ok(resp, "create folder")?;
        Ok(())
    }

    fn folder_rename(&self, account_id: &str, from: &str, to: &str) -> Result<(), ListError> {
        self.check_handle(account_id)?;
        // A well-known name means Microsoft 365's own folder (as read and
        // move take it), never a folder of the person's that shares the
        // word: those aren't renamed, and no lookup is made.
        if let Some(id) = well_known_folder(from) {
            return Err(ListError::Usage(format!(
                "'{}' is one of Microsoft 365's own folders ({id}); {PRODUCT_NAME} renames only folders you made. \
                 To rename a folder of yours with that name, give its path (e.g. \"Projects/{}\").",
                from.trim(),
                from.trim()
            )));
        }
        let tree = self.folder_tree()?;
        let id = tree.folders[match_folder(&tree, from)?].id.clone();
        let url = Self::url(&format!("/me/mailFolders/{}", path_encode(&id)));
        let body = serde_json::json!({ "displayName": to });
        let resp = self.send(GraphMethod::Patch, &url, Some(&body)).map_err(ListError::Engine)?;
        if self.json_ok(resp, "rename folder").map_err(ListError::Engine)?.is_none() {
            // Gone since it was looked up: nothing was renamed, and the
            // rename is not sent again.
            let now = self.folder_tree()?;
            return Err(ListError::UnknownFolder {
                requested: from.trim().to_string(),
                available: now.folders.into_iter().map(|f| f.path).collect(),
            });
        }
        Ok(())
    }

    /// Every folder by path (`Inbox/Quotes` for one inside Inbox): the
    /// names `--folder` and `move` take back.
    fn folder_list(&self, account_id: &str) -> Result<Vec<String>, String> {
        self.check_handle(account_id)?;
        let tree = self.folder_tree().map_err(|e| e.to_string())?;
        Ok(tree.folders.into_iter().map(|f| f.path).collect())
    }
}

/// Pull the human `error.message` out of a Graph error body (`{"error":
/// {"code","message"}}`), else a short raw excerpt. Never a token (Graph
/// error bodies carry none; the Bearer only ever rides a REQUEST header).
pub(crate) fn graph_error_excerpt(body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(msg) = v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
            return msg.chars().take(200).collect();
        }
    }
    body.chars().take(200).collect()
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — scripted mock GraphHttp + fixtures. No network, no
// token, no M365, no sends (house rules / prd §11.16).
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    fn test_inbox(id: &str) -> MailExternalInbox {
        MailExternalInbox {
            id: id.to_string(),
            owner_project_id: "p1".to_string(),
            email_address: "user@company.com".to_string(),
            display_name: Some("User".to_string()),
            kind: "graph".to_string(),
            host: "graph.microsoft.com".to_string(),
            port: 443,
            tls: "implicit-tls".to_string(),
            username: "user@company.com".to_string(),
            drafts_folder: None,
            status: "connected".to_string(),
            last_checked_at: None,
            last_error: None,
            created_at: 0,
            smtp_host: None,
            smtp_port: None,
            smtp_tls: None,
        }
    }

    /// One recorded request (verb + url + body) — the mock's assertion
    /// surface. A DELETE can never appear here: [`GraphMethod`] has no
    /// Delete variant (the no-hard-delete guarantee is structural).
    #[derive(Debug, Clone)]
    struct Seen {
        method: GraphMethod,
        url: String,
        body: Option<serde_json::Value>,
    }

    /// Scripted mock: pops queued JSON replies for `send` (records every
    /// request), serves canned bytes for `get_bytes`. Never a token — the
    /// trait carries none by construction.
    struct MockGraph {
        replies: Mutex<VecDeque<(u16, Option<u64>, String)>>,
        bytes: Mutex<VecDeque<Vec<u8>>>,
        seen: Mutex<Vec<Seen>>,
    }

    impl MockGraph {
        fn new(replies: Vec<(u16, Option<u64>, &str)>) -> Arc<Self> {
            Arc::new(Self {
                replies: Mutex::new(
                    replies.into_iter().map(|(s, ra, b)| (s, ra, b.to_string())).collect(),
                ),
                bytes: Mutex::new(VecDeque::new()),
                seen: Mutex::new(Vec::new()),
            })
        }
        fn with_bytes(self: &Arc<Self>, b: Vec<u8>) {
            self.bytes.lock().unwrap().push_back(b);
        }
        fn seen(&self) -> Vec<Seen> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl GraphHttp for MockGraph {
        fn send(
            &self,
            method: GraphMethod,
            url: &str,
            body: Option<&serde_json::Value>,
        ) -> Result<GraphResponse, String> {
            self.seen.lock().unwrap().push(Seen {
                method,
                url: url.to_string(),
                body: body.cloned(),
            });
            let (status, retry_after, body) = self
                .replies
                .lock()
                .unwrap()
                .pop_front()
                .expect("mock ran out of scripted replies");
            Ok(GraphResponse { status, retry_after, body })
        }
        fn get_bytes(&self, url: &str) -> Result<Vec<u8>, String> {
            self.seen.lock().unwrap().push(Seen {
                method: GraphMethod::Get,
                url: url.to_string(),
                body: None,
            });
            Ok(self.bytes.lock().unwrap().pop_front().unwrap_or_default())
        }
    }

    fn no_sleep() -> Box<dyn Fn(Duration) + Send + Sync> {
        Box::new(|_| {})
    }

    fn backend(mock: Arc<MockGraph>) -> GraphBackend {
        GraphBackend::with_sleep(test_inbox("row-1"), mock, no_sleep())
    }

    // ── query mapping (⚠ LIVE-BOX #1) ──

    #[test]
    fn list_query_maps_listfilter_to_odata() {
        let f = ListFilter {
            unread_only: true,
            after_unix: Some(1_783_468_800),  // 2026-07-08T00:00:00Z
            before_unix: Some(1_783_555_200), // 2026-07-09T00:00:00Z
            offset: 20,
            ..Default::default()
        };
        let pairs = build_list_query(&f, 15);
        let map: std::collections::HashMap<_, _> = pairs.iter().cloned().collect();
        assert_eq!(map["$orderby"], "receivedDateTime desc");
        assert_eq!(map["$top"], "15");
        assert_eq!(map["$skip"], "20");
        let filter = &map["$filter"];
        assert!(filter.contains("isRead eq false"), "{filter}");
        assert!(filter.contains("receivedDateTime ge 2026-07-08T00:00:00Z"), "{filter}");
        assert!(filter.contains("receivedDateTime lt 2026-07-09T00:00:00Z"), "{filter}");
        assert!(filter.contains(" and "), "clauses AND-joined: {filter}");
        assert!(map.contains_key("$select"));
    }

    #[test]
    fn list_query_search_drops_orderby_and_filter() {
        // Graph forbids $search WITH $orderby/$filter — a query request
        // must carry ONLY $search (+ $top/$select).
        let f = ListFilter {
            unread_only: true,
            query: Some("invoice \"q1\"".to_string()),
            after_unix: Some(1_783_468_800),
            ..Default::default()
        };
        let pairs = build_list_query(&f, 10);
        let keys: Vec<&str> = pairs.iter().map(|(k, _)| *k).collect();
        assert!(keys.contains(&"$search"), "{keys:?}");
        assert!(!keys.contains(&"$orderby"), "no $orderby with $search: {keys:?}");
        assert!(!keys.contains(&"$filter"), "no $filter with $search: {keys:?}");
        let search = pairs.iter().find(|(k, _)| *k == "$search").map(|(_, v)| v).unwrap();
        assert_eq!(search, "\"invoice  q1 \"", "quotes neutralized, wrapped: {search}");
        // A trailing backslash can't escape the closing quote.
        let f = ListFilter { query: Some("path\\".to_string()), ..Default::default() };
        let pairs = build_list_query(&f, 10);
        let search = pairs.iter().find(|(k, _)| *k == "$search").map(|(_, v)| v).unwrap();
        assert_eq!(search, "\"path \"", "{search}");
    }

    #[test]
    fn list_offset_zero_omits_skip() {
        let pairs = build_list_query(&ListFilter::default(), 25);
        assert!(!pairs.iter().any(|(k, _)| *k == "$skip"), "offset 0 → no $skip");
        assert!(pairs.iter().any(|(k, v)| *k == "$top" && v == "25"));
    }

    // ── list parse + folder targeting ──

    #[test]
    fn list_inbox_builds_url_and_parses_summaries() {
        let reply = r#"{"value":[
            {"id":"AAA","subject":"Hi","receivedDateTime":"2026-07-08T10:15:00Z",
             "isRead":false,"hasAttachments":true,"conversationId":"C1",
             "from":{"emailAddress":{"name":"GitHub","address":"noreply@github.com"}},
             "toRecipients":[{"emailAddress":{"address":"user@company.com"}}]}
        ]}"#;
        let mock = MockGraph::new(vec![(200, None, reply)]);
        let be = backend(mock.clone());
        let out = be
            .list_inbox("row-1", &ListFilter::default(), 20)
            .expect("list");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].id, "graph:AAA");
        assert_eq!(out[0].subject, "Hi");
        assert_eq!(out[0].from[0].email, "noreply@github.com");
        assert!(out[0].unread && out[0].has_attachment);
        // The URL targets the Inbox well-known folder with the query.
        let seen = mock.seen();
        assert_eq!(seen[0].method, GraphMethod::Get);
        assert!(seen[0].url.contains("/me/mailFolders/inbox/messages"), "{}", seen[0].url);
        // Keys stay literal (`$orderby`); only VALUES are percent-encoded.
        assert!(seen[0].url.contains("$orderby=receivedDateTime%20desc"), "{}", seen[0].url);
    }

    #[test]
    fn list_junk_and_named_folders_target_the_right_segment() {
        let mock = MockGraph::new(vec![(200, None, r#"{"value":[]}"#)]);
        let be = backend(mock.clone());
        be.list_inbox(
            "row-1",
            &ListFilter { folder: MailFolder::Junk, ..Default::default() },
            5,
        )
        .unwrap();
        assert!(mock.seen()[0].url.contains("/me/mailFolders/junkemail/messages"));

        let mock2 = MockGraph::new(vec![(200, None, r#"{"value":[]}"#)]);
        let be2 = backend(mock2.clone());
        be2.list_inbox(
            "row-1",
            &ListFilter { folder: MailFolder::Named("archive".into()), ..Default::default() },
            5,
        )
        .unwrap();
        assert!(mock2.seen()[0].url.contains("/me/mailFolders/archive/messages"));
    }

    // ── read + shaping through the seam ──

    #[test]
    fn read_fetches_full_with_attachments_and_shapes_markers() {
        use crate::mail::messages::{shape_full_json, MARKER_BEGIN, MARKER_END};
        let msg = r#"{"id":"AAA","subject":"Verify","receivedDateTime":"2026-07-08T10:15:00Z",
            "isRead":true,"hasAttachments":true,"conversationId":"C1",
            "from":{"emailAddress":{"name":"GitHub","address":"noreply@github.com"}},
            "toRecipients":[{"emailAddress":{"address":"user@company.com"}}],
            "ccRecipients":[{"emailAddress":{"address":"cc@company.com"}}],
            "body":{"contentType":"html","content":"<p>Your code is <b>424242</b>.</p>"},
            "internetMessageHeaders":[
              {"name":"Authentication-Results","value":"spf=pass; dkim=fail; dmarc=none"}]}"#;
        let atts = r#"{"value":[{"id":"ATT1","name":"invite.ics","contentType":"text/calendar","size":512}]}"#;
        let mock = MockGraph::new(vec![(200, None, msg), (200, None, atts)]);
        let be = backend(mock.clone());
        let full = be.fetch_full("row-1", "graph:AAA").expect("read").expect("some");
        assert_eq!(full.summary.subject, "Verify");
        assert_eq!(full.cc[0].email, "cc@company.com");
        assert_eq!(full.attachments.len(), 1);
        assert_eq!(full.attachments[0].filename.as_deref(), Some("invite.ics"));
        assert!(full.html.is_some() && full.text.is_none());
        // The route-layer shaping wraps the (html-stripped) body + verdicts.
        let v = shape_full_json("user@company.com", &full, false, &crate::mail::messages::AuthAuthority::Provider);
        let text = v["text"].as_str().unwrap();
        assert!(text.starts_with(MARKER_BEGIN) && text.ends_with(MARKER_END));
        assert!(text.contains("Your code is 424242."));
        assert_eq!(v["authResults"]["spf"], "pass");
        assert_eq!(v["authResults"]["dkim"], "fail");
        // The full message GET carried $select but never a token in the URL.
        let seen = mock.seen();
        assert!(seen[0].url.contains("/me/messages/AAA"));
        assert!(seen.iter().all(|s| !s.url.contains("Bearer") && !s.url.to_lowercase().contains("token")));
    }

    #[test]
    fn read_unknown_id_is_masked_none() {
        // 404 → Ok(None) (the route masks it); a non-graph token → None.
        let mock = MockGraph::new(vec![(404, None, r#"{"error":{"code":"ErrorItemNotFound"}}"#)]);
        let be = backend(mock);
        assert!(be.fetch_full("row-1", "graph:MISSING").unwrap().is_none());
        let mock2 = MockGraph::new(vec![]);
        let be2 = backend(mock2);
        assert!(be2.fetch_full("row-1", "uid:1:2").unwrap().is_none());
    }

    #[test]
    fn mark_seen_patches_isread_true() {
        let mock = MockGraph::new(vec![(200, None, r#"{"id":"AAA","isRead":true}"#)]);
        let be = backend(mock.clone());
        be.mark_seen("row-1", "graph:AAA").expect("mark");
        let seen = mock.seen();
        assert_eq!(seen[0].method, GraphMethod::Patch);
        assert!(seen[0].url.ends_with("/me/messages/AAA"));
        assert_eq!(seen[0].body.as_ref().unwrap()["isRead"], true);
    }

    // ── manage: move / archive / delete-to-DeletedItems / flag / folders ──

    #[test]
    fn delete_moves_to_deleteditems_never_hard_delete() {
        let mock = MockGraph::new(vec![(200, None, r#"{"id":"BBB"}"#)]);
        let be = backend(mock.clone());
        let out = be.trash_message("row-1", "graph:AAA").expect("trash");
        assert_eq!(out.folder.as_deref(), Some("deleteditems"));
        let seen = mock.seen();
        // Exactly one POST …/move with destinationId=deleteditems.
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, GraphMethod::Post);
        assert!(seen[0].url.ends_with("/me/messages/AAA/move"), "{}", seen[0].url);
        assert_eq!(seen[0].body.as_ref().unwrap()["destinationId"], "deleteditems");
        // PROOF: no request in the whole module is ever a hard DELETE —
        // GraphMethod has no Delete variant, and no /$value hard-delete
        // path exists. The recorder can only hold Get/Post/Patch.
        assert!(seen.iter().all(|s| s.method != GraphMethod::Get || !s.url.contains("/move")));
    }

    #[test]
    fn move_and_archive_target_the_right_destinations() {
        let mock = MockGraph::new(vec![(200, None, "{}")]);
        let be = backend(mock.clone());
        be.archive_message("row-1", "graph:AAA").expect("archive");
        assert_eq!(mock.seen()[0].body.as_ref().unwrap()["destinationId"], "archive");

        let mock2 = MockGraph::new(vec![(200, None, "{}")]);
        let be2 = backend(mock2.clone());
        be2.move_message("row-1", "graph:AAA", &MailFolder::Junk).expect("move");
        assert_eq!(mock2.seen()[0].body.as_ref().unwrap()["destinationId"], "junkemail");
    }

    #[test]
    fn set_flags_patches_isread_and_flag() {
        let mock = MockGraph::new(vec![(200, None, "{}")]);
        let be = backend(mock.clone());
        be.set_flags("row-1", "graph:AAA", Some(false), Some(true)).expect("flags");
        let body = mock.seen()[0].body.clone().unwrap();
        assert_eq!(body["isRead"], false);
        assert_eq!(body["flag"]["flagStatus"], "flagged");
    }

    #[test]
    fn folder_create_and_list() {
        let mock = MockGraph::new(vec![(201, None, r#"{"id":"F1","displayName":"Receipts"}"#)]);
        let be = backend(mock.clone());
        be.folder_create("row-1", "Receipts").expect("create");
        assert_eq!(mock.seen()[0].body.as_ref().unwrap()["displayName"], "Receipts");

        let mock2 = MockGraph::new(vec![(
            200,
            None,
            r#"{"value":[{"id":"F0","displayName":"Inbox"},{"id":"F1","displayName":"Receipts"}]}"#,
        )]);
        let be2 = backend(mock2);
        let names = be2.folder_list("row-1").expect("list");
        assert_eq!(names, vec!["Inbox".to_string(), "Receipts".to_string()]);
    }

    #[test]
    fn folder_rename_resolves_id_then_patches() {
        // First reply: the folder lookup; second: the PATCH.
        let mock = MockGraph::new(vec![
            (200, None, r#"{"value":[{"id":"F9","displayName":"Old"}]}"#),
            (200, None, r#"{"id":"F9","displayName":"New"}"#),
        ]);
        let be = backend(mock.clone());
        be.folder_rename("row-1", "Old", "New").expect("rename");
        let seen = mock.seen();
        assert_eq!(seen[1].method, GraphMethod::Patch);
        assert!(seen[1].url.ends_with("/me/mailFolders/F9"));
        assert_eq!(seen[1].body.as_ref().unwrap()["displayName"], "New");
    }

    // ── draft (createReply → PATCH body; NEVER send) ──

    #[test]
    fn draft_creates_reply_then_patches_body_never_sends() {
        let mock = MockGraph::new(vec![
            (201, None, r#"{"id":"DRAFT1"}"#),          // createReply → draft
            (200, None, r#"{"id":"DRAFT1"}"#),          // PATCH body
        ]);
        let be = backend(mock.clone());
        let folder = be.save_reply_draft("row-1", "graph:AAA", "Thanks!").expect("draft");
        assert_eq!(folder, "Drafts");
        let seen = mock.seen();
        assert_eq!(seen[0].method, GraphMethod::Post);
        assert!(seen[0].url.ends_with("/me/messages/AAA/createReply"), "{}", seen[0].url);
        assert_eq!(seen[1].method, GraphMethod::Patch);
        assert_eq!(seen[1].body.as_ref().unwrap()["body"]["content"], "Thanks!");
        // NEVER a /send — the user reviews + sends themselves.
        assert!(seen.iter().all(|s| !s.url.contains("/send")), "no send: {seen:?}");
    }

    /// A draft whose To was replaced (`--to`, or a reply to our own sent
    /// item, where createReply addresses us): the PATCH overwrites
    /// createReply's recipient with exactly the planned To.
    #[test]
    fn a_replaced_to_overwrites_create_replys_recipient() {
        let mock = MockGraph::new(vec![
            (201, None, r#"{"id":"DRAFT2","toRecipients":[{"emailAddress":{"address":"me@shop.example"}}]}"#),
            (200, None, r#"{"id":"DRAFT2"}"#),
        ]);
        let be = backend(mock.clone());
        let to = vec!["ada@example.com".to_string(), "bo@example.com".to_string()];
        be.save_reply_draft_with("row-1", "graph:AAA", "Following up", &to, true, &["cy@example.com".to_string()], &[], &[])
            .expect("draft");
        let seen = mock.seen();
        let patch = seen[1].body.as_ref().expect("patch body");
        let got: Vec<&str> = patch["toRecipients"]
            .as_array()
            .expect("toRecipients")
            .iter()
            .map(|r| r["emailAddress"]["address"].as_str().expect("address"))
            .collect();
        assert_eq!(got, ["ada@example.com", "bo@example.com"], "never back to ourselves: {patch}");
        assert_eq!(patch["ccRecipients"][0]["emailAddress"]["address"], "cy@example.com");
    }

    // ── MCS2: send, reply, compose drafts, attachments ──

    fn att<'a>(name: &'a str, bytes: &'a [u8]) -> GraphAttachment<'a> {
        GraphAttachment { filename: name, content_type: "application/pdf", bytes }
    }

    #[test]
    fn send_mail_posts_sendmail_with_bcc_attachments_and_saves_to_sent() {
        let mock = MockGraph::new(vec![(202, None, "")]);
        let be = backend(mock.clone());
        let pdf = b"%PDF-1.7 tiny".to_vec();
        let r = be
            .send_mail(
                "row-1",
                &["pat@dest.example".to_string()],
                &["cc@dest.example".to_string()],
                &["owner@shop.example".to_string()],
                "Quarterly",
                "Numbers attached.",
                &[att("q.pdf", &pdf)],
            )
            .expect("send");
        assert_eq!(r.to, vec!["pat@dest.example".to_string()]);
        assert_eq!(r.attachments, vec!["q.pdf".to_string()]);
        let seen = mock.seen();
        assert_eq!(seen.len(), 1, "one request");
        assert_eq!(seen[0].method, GraphMethod::Post);
        assert!(seen[0].url.ends_with("/me/sendMail"), "{}", seen[0].url);
        let b = seen[0].body.clone().unwrap();
        assert_eq!(b["saveToSentItems"], true);
        let m = &b["message"];
        assert_eq!(m["subject"], "Quarterly");
        assert_eq!(m["body"]["contentType"], "text");
        assert_eq!(m["toRecipients"][0]["emailAddress"]["address"], "pat@dest.example");
        assert_eq!(m["ccRecipients"][0]["emailAddress"]["address"], "cc@dest.example");
        assert_eq!(m["bccRecipients"][0]["emailAddress"]["address"], "owner@shop.example");
        assert_eq!(m["attachments"][0]["@odata.type"], "#microsoft.graph.fileAttachment");
        assert_eq!(m["attachments"][0]["name"], "q.pdf");
        use base64::engine::general_purpose::STANDARD;
        assert_eq!(m["attachments"][0]["contentBytes"], STANDARD.encode(&pdf));
    }

    #[test]
    fn send_mail_refuses_an_attachment_over_3mb_before_any_request() {
        let mock = MockGraph::new(vec![]); // any request would panic
        let be = backend(mock.clone());
        let big = vec![0u8; GRAPH_INLINE_ATTACHMENT_MAX + 1];
        let err = be
            .send_mail("row-1", &["a@b.example".into()], &[], &[], "s", "b", &[att("big.bin", &big)])
            .expect_err("too large");
        assert!(matches!(&err, GraphSendError::TooLarge(h) if h.contains("3 MB")), "{err:?}");
        assert!(mock.seen().is_empty());
        // Two files under 3 MB each but over 4 MB together are refused too.
        let two = vec![0u8; 2 * 1024 * 1024];
        let err = be
            .send_mail(
                "row-1",
                &["a@b.example".into()],
                &[],
                &[],
                "s",
                "b",
                &[att("a.bin", &two), att("b.bin", &two)],
            )
            .expect_err("request too large");
        assert!(matches!(&err, GraphSendError::TooLarge(h) if h.contains("4 MB")), "{err:?}");
    }

    #[test]
    fn send_mail_maps_graph_errors_without_leaking_the_body() {
        let mock = MockGraph::new(vec![(
            403,
            None,
            r#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied. Check credentials"}}"#,
        )]);
        let be = backend(mock);
        let err = be
            .send_mail("row-1", &["a@b.example".into()], &[], &[], "s", "secret body", &[])
            .expect_err("denied");
        match err {
            GraphSendError::Engine(h) => {
                assert!(h.contains("403") && h.contains("Access is denied"), "{h}");
                assert!(!h.contains("secret body"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn send_reply_creates_patches_attaches_then_sends_to_the_locked_sender() {
        let mock = MockGraph::new(vec![
            (
                201,
                None,
                r#"{"id":"R1","subject":"RE: Hi","toRecipients":[{"emailAddress":{"address":"alice@example.com"}}]}"#,
            ),
            (200, None, r#"{"id":"R1"}"#),
            (201, None, r#"{"id":"ATT1"}"#),
            (202, None, ""),
        ]);
        let be = backend(mock.clone());
        let r = be
            .send_reply(
                "row-1",
                "graph:AAA",
                "Thanks!",
                &[],
                &[],
                &["owner@shop.example".to_string()],
                &[att("n.pdf", b"x")],
            )
            .expect("reply");
        assert_eq!(r.to, vec!["alice@example.com".to_string()]);
        assert_eq!(r.subject, "RE: Hi");
        let seen = mock.seen();
        assert!(seen[0].url.ends_with("/me/messages/AAA/createReply"), "{}", seen[0].url);
        assert_eq!(seen[1].method, GraphMethod::Patch);
        assert_eq!(seen[1].body.as_ref().unwrap()["body"]["content"], "Thanks!");
        assert_eq!(
            seen[1].body.as_ref().unwrap()["bccRecipients"][0]["emailAddress"]["address"],
            "owner@shop.example"
        );
        assert!(seen[2].url.ends_with("/me/messages/R1/attachments"), "{}", seen[2].url);
        assert_eq!(seen[3].method, GraphMethod::Post);
        assert!(seen[3].url.ends_with("/me/messages/R1/send"), "{}", seen[3].url);
        assert!(seen.iter().all(|s| !s.url.ends_with("/sendMail")));
    }

    /// `--reply-all` / `--cc` on a Microsoft 365 reply: Graph's locked
    /// recipient stays first, the planned others join To (no repeats, any
    /// case), Cc rides `ccRecipients`; a plain reply leaves To alone.
    #[test]
    fn send_reply_adds_the_planned_to_and_cc_after_the_locked_sender() {
        let created = r#"{"id":"R1","subject":"RE: Hi","toRecipients":[{"emailAddress":{"address":"alice@example.com"}}]}"#;
        let mock = MockGraph::new(vec![(201, None, created), (200, None, r#"{"id":"R1"}"#), (202, None, "")]);
        let be = backend(mock.clone());
        let r = be
            .send_reply(
                "row-1",
                "graph:AAA",
                "All of you",
                &["Alice@Example.com".to_string(), "bo@example.com".to_string()],
                &["cy@example.com".to_string(), "bo@example.com".to_string()],
                &[],
                &[],
            )
            .expect("reply-all");
        assert_eq!(r.to, vec!["alice@example.com".to_string(), "bo@example.com".to_string()]);
        assert_eq!(r.cc, vec!["cy@example.com".to_string()]);
        let patch = mock.seen()[1].body.clone().expect("patch body");
        let addrs = |k: &str| -> Vec<String> {
            patch[k]
                .as_array()
                .unwrap_or_else(|| panic!("no {k} in {patch}"))
                .iter()
                .map(|r| r["emailAddress"]["address"].as_str().expect("address").to_string())
                .collect()
        };
        assert_eq!(addrs("toRecipients"), ["alice@example.com", "bo@example.com"]);
        assert_eq!(addrs("ccRecipients"), ["cy@example.com"]);
        assert!(patch.get("bccRecipients").is_none(), "{patch}");

        let mock = MockGraph::new(vec![(201, None, created), (200, None, r#"{"id":"R1"}"#), (202, None, "")]);
        backend(mock.clone()).send_reply("row-1", "graph:AAA", "Just you", &[], &[], &[], &[]).expect("reply");
        let patch = mock.seen()[1].body.clone().expect("patch body");
        assert!(patch.get("toRecipients").is_none() && patch.get("ccRecipients").is_none(), "{patch}");
    }

    #[test]
    fn send_reply_to_a_missing_message_is_not_found() {
        let mock = MockGraph::new(vec![(404, None, r#"{"error":{"code":"ErrorItemNotFound"}}"#)]);
        let be = backend(mock);
        let err = be.send_reply("row-1", "graph:GONE", "x", &[], &[], &[], &[]).expect_err("gone");
        assert!(matches!(err, GraphSendError::NotFound(_)), "{err:?}");
    }

    #[test]
    fn compose_draft_posts_a_message_and_attachments_and_never_sends() {
        let mock = MockGraph::new(vec![(201, None, r#"{"id":"D1"}"#), (201, None, r#"{"id":"A1"}"#)]);
        let be = backend(mock.clone());
        let folder = be
            .save_compose_draft(
                "row-1",
                &["pat@dest.example".to_string()],
                &[],
                &["hidden@dest.example".to_string()],
                "Proposal",
                "Draft text",
                &[att("p.pdf", b"pdf")],
            )
            .expect("draft");
        assert_eq!(folder, "Drafts");
        let seen = mock.seen();
        assert!(seen[0].url.ends_with("/me/messages"), "{}", seen[0].url);
        let b = seen[0].body.clone().unwrap();
        assert_eq!(b["subject"], "Proposal");
        assert_eq!(b["toRecipients"][0]["emailAddress"]["address"], "pat@dest.example");
        assert_eq!(b["bccRecipients"][0]["emailAddress"]["address"], "hidden@dest.example");
        assert!(seen[1].url.ends_with("/me/messages/D1/attachments"), "{}", seen[1].url);
        assert_eq!(seen[1].body.as_ref().unwrap()["name"], "p.pdf");
        assert!(seen.iter().all(|s| !s.url.contains("/send")), "a draft never sends: {seen:?}");
    }

    #[test]
    fn reply_draft_with_attachment_never_sends() {
        let mock = MockGraph::new(vec![
            (201, None, r#"{"id":"DR","toRecipients":[]}"#),
            (200, None, r#"{"id":"DR"}"#),
            (201, None, r#"{"id":"A1"}"#),
        ]);
        let be = backend(mock.clone());
        be.save_reply_draft_with("row-1", "graph:AAA", "ok", &[], false, &[], &[], &[att("a.txt", b"a")]).expect("draft");
        let seen = mock.seen();
        assert_eq!(seen.len(), 3);
        assert!(seen.iter().all(|s| !s.url.contains("/send")), "{seen:?}");
    }

    #[test]
    fn reply_preview_reads_the_source_sender_and_subject() {
        let msg = r#"{"id":"AAA","subject":"Lunch?","receivedDateTime":"2026-07-08T10:15:00Z",
            "isRead":true,"hasAttachments":false,
            "from":{"emailAddress":{"name":"Alice","address":"alice@example.com"}},
            "toRecipients":[],"body":{"contentType":"text","content":"hi"}}"#;
        let mock = MockGraph::new(vec![(200, None, msg)]);
        let be = backend(mock);
        let (to, subject) = be.reply_preview("row-1", "graph:AAA").unwrap().expect("some");
        assert_eq!(to, "alice@example.com");
        assert_eq!(subject, "Re: Lunch?");
        let mock = MockGraph::new(vec![(404, None, "{}")]);
        assert!(backend(mock).reply_preview("row-1", "graph:NOPE").unwrap().is_none());
    }

    // ── attachments (bytes over get_bytes) ──

    #[test]
    fn fetch_blob_attachment_and_raw_message() {
        let mock = MockGraph::new(vec![]);
        mock.with_bytes(b"ICS-BYTES".to_vec());
        let be = backend(mock.clone());
        let att_token = encode_att_blob("AAA", "ATT1");
        let bytes = be.fetch_blob("row-1", &att_token, "invite.ics", "text/calendar").expect("att");
        assert_eq!(bytes, b"ICS-BYTES");
        // The `$value` path literal is not encoded; only the opaque ids are.
        assert!(mock.seen()[0].url.ends_with("/me/messages/AAA/attachments/ATT1/$value"));

        let mock2 = MockGraph::new(vec![]);
        mock2.with_bytes(b"RAW-MIME".to_vec());
        let be2 = backend(mock2.clone());
        let raw = be2.fetch_blob("row-1", "graph:AAA", "message.eml", "message/rfc822").expect("raw");
        assert_eq!(raw, b"RAW-MIME");
        assert!(mock2.seen()[0].url.ends_with("/me/messages/AAA/$value"));
    }

    // ── throttling (⚠ LIVE-BOX #3) ──

    #[test]
    fn throttle_429_retry_after_is_honored_then_succeeds() {
        // 429 with Retry-After: 2, then a 200 — the backend must retry.
        let mock = MockGraph::new(vec![
            (429, Some(2), r#"{"error":{"code":"TooManyRequests"}}"#),
            (200, None, r#"{"value":[]}"#),
        ]);
        let slept: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
        let slept_c = slept.clone();
        let be = GraphBackend::with_sleep(
            test_inbox("row-1"),
            mock.clone(),
            Box::new(move |d| slept_c.lock().unwrap().push(d.as_secs())),
        );
        let out = be.list_inbox("row-1", &ListFilter::default(), 10).expect("list after retry");
        assert!(out.is_empty());
        assert_eq!(mock.seen().len(), 2, "one retry after the 429");
        assert_eq!(*slept.lock().unwrap(), vec![2], "honored Retry-After: 2s");
    }

    #[test]
    fn throttle_retry_after_is_capped() {
        // A hostile Retry-After is capped so a request never parks forever.
        let mock = MockGraph::new(vec![
            (429, Some(99_999), r#"{}"#),
            (200, None, r#"{"value":[]}"#),
        ]);
        let slept: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(Vec::new()));
        let slept_c = slept.clone();
        let be = GraphBackend::with_sleep(
            test_inbox("row-1"),
            mock,
            Box::new(move |d| slept_c.lock().unwrap().push(d.as_secs())),
        );
        be.list_inbox("row-1", &ListFilter::default(), 10).expect("list");
        assert_eq!(*slept.lock().unwrap(), vec![RETRY_AFTER_CAP_SECS]);
    }

    #[test]
    fn throttle_gives_up_after_bounded_retries() {
        // Persistent 429s: bounded retries, then the throttle surfaces.
        let replies: Vec<(u16, Option<u64>, &str)> =
            std::iter::repeat((429u16, Some(0u64), r#"{"error":{"message":"throttled"}}"#))
                .take((MAX_THROTTLE_RETRIES + 1) as usize)
                .collect();
        let mock = MockGraph::new(replies);
        let be = backend(mock.clone());
        let err = be.list_inbox("row-1", &ListFilter::default(), 10).expect_err("throttled");
        assert!(err.to_string().contains("429"), "{err}");
        assert_eq!(mock.seen().len(), (MAX_THROTTLE_RETRIES + 1) as usize);
    }

    // ── id / token helpers ──

    #[test]
    fn graph_id_and_att_blob_round_trip() {
        assert_eq!(encode_graph_email_id("AAA"), "graph:AAA");
        assert_eq!(decode_graph_email_id("graph:AAA"), Some("AAA"));
        assert_eq!(decode_graph_email_id("uid:1:2"), None);
        let t = encode_att_blob("msg/+id", "att=id");
        assert_eq!(decode_att_blob(&t), Some(("msg/+id".to_string(), "att=id".to_string())));
        assert_eq!(decode_att_blob("gatt_!!!"), None);
        assert_eq!(decode_att_blob("nope"), None);
    }

    #[test]
    fn path_encode_escapes_reserved_id_bytes() {
        // Opaque ids with URL-reserved bytes survive as a safe path seg.
        let enc = path_encode("AAMk/Ag+=b");
        assert!(!enc.contains('/') && !enc.contains('+') && !enc.contains('='), "{enc}");
    }

    #[test]
    fn non_2xx_error_excerpt_carries_graph_message_not_body_dump() {
        assert_eq!(
            graph_error_excerpt(r#"{"error":{"code":"X","message":"be nice"}}"#),
            "be nice"
        );
    }

    // ── folders by name: the folder tree (0.47.6) ──

    /// A `/me/mailFolders` (or `…/childFolders`) page: `(id, name,
    /// children)` each.
    fn folder_page(folders: &[(&str, &str, u32)]) -> String {
        let value: Vec<serde_json::Value> = folders
            .iter()
            .map(|(id, name, kids)| serde_json::json!({"id": id, "displayName": name, "childFolderCount": kids}))
            .collect();
        serde_json::json!({ "value": value }).to_string()
    }

    #[test]
    fn list_named_custom_folder_resolves_its_id_first() {
        // A folder the person made is not a well-known name: K5 looks it
        // up and lists messages by its id, never by the typed name (Graph
        // answers "Id is malformed" to a display name).
        let tree = folder_page(&[("ID-INBOX", "Inbox", 0), ("ID-QUOTES", "Quotes", 0)]);
        let mock = MockGraph::new(vec![(200, None, &tree), (200, None, r#"{"value":[]}"#)]);
        let be = backend(mock.clone());
        be.list_inbox("row-1", &ListFilter { folder: MailFolder::Named("quotes".into()), ..Default::default() }, 5)
            .expect("list");
        let seen = mock.seen();
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert!(seen[0].url.contains("/me/mailFolders?"), "{}", seen[0].url);
        assert!(seen[1].url.contains("/me/mailFolders/ID-QUOTES/messages"), "{}", seen[1].url);
        assert!(!seen.iter().any(|s| s.url.contains("/mailFolders/quotes")), "{seen:?}");
    }

    #[test]
    fn a_child_folder_resolves_by_its_name_and_by_its_path() {
        for want in ["Quotes", "inbox/QUOTES", " Inbox / Quotes "] {
            let top = folder_page(&[("ID-INBOX", "Inbox", 1), ("ID-ARCH", "Archive", 0)]);
            let kids = folder_page(&[("ID-Q", "Quotes", 0)]);
            let mock = MockGraph::new(vec![(200, None, &top), (200, None, &kids), (200, None, r#"{"value":[]}"#)]);
            let be = backend(mock.clone());
            be.list_inbox("row-1", &ListFilter { folder: MailFolder::Named(want.into()), ..Default::default() }, 5)
                .unwrap_or_else(|e| panic!("{want}: {e}"));
            let seen = mock.seen();
            assert!(seen[1].url.contains("/me/mailFolders/ID-INBOX/childFolders"), "{want}: {}", seen[1].url);
            assert!(seen[2].url.contains("/me/mailFolders/ID-Q/messages"), "{want}: {}", seen[2].url);
        }
    }

    #[test]
    fn a_name_two_folders_share_is_an_error_naming_both_paths() {
        let top = folder_page(&[("ID-INBOX", "Inbox", 1), ("ID-CLIENTS", "Clients", 1)]);
        let inbox_kids = folder_page(&[("ID-Q1", "Quotes", 0)]);
        let client_kids = folder_page(&[("ID-Q2", "Quotes", 0)]);
        let mock =
            MockGraph::new(vec![(200, None, &top), (200, None, &inbox_kids), (200, None, &client_kids)]);
        let be = backend(mock.clone());
        let err = be
            .list_inbox("row-1", &ListFilter { folder: MailFolder::Named("Quotes".into()), ..Default::default() }, 5)
            .expect_err("ambiguous");
        match err {
            ListError::Usage(hint) => {
                assert!(hint.contains("Inbox/Quotes") && hint.contains("Clients/Quotes"), "{hint}");
                assert!(hint.contains("more than one folder"), "{hint}");
            }
            other => panic!("expected a usage error, got {other:?}"),
        }
        // No message list was asked for.
        assert!(!mock.seen().iter().any(|s| s.url.contains("/messages")), "{:?}", mock.seen());
    }

    #[test]
    fn an_unknown_folder_lists_every_folder_by_path() {
        let top = folder_page(&[("ID-INBOX", "Inbox", 1), ("ID-ARCH", "Archive", 0)]);
        let kids = folder_page(&[("ID-Q", "Quotes", 0)]);
        let mock = MockGraph::new(vec![(200, None, &top), (200, None, &kids)]);
        let be = backend(mock);
        let err = be
            .list_inbox("row-1", &ListFilter { folder: MailFolder::Named("Qoutes".into()), ..Default::default() }, 5)
            .expect_err("unknown");
        match err {
            ListError::UnknownFolder { requested, available } => {
                assert_eq!(requested, "Qoutes");
                assert_eq!(available, vec!["Inbox".to_string(), "Inbox/Quotes".to_string(), "Archive".to_string()]);
            }
            other => panic!("expected UnknownFolder, got {other:?}"),
        }
    }

    #[test]
    fn well_known_names_never_read_the_folder_tree() {
        for (want, id) in [("Sent Items", "sentitems"), ("deleted", "deleteditems"), ("JUNK", "junkemail")] {
            // One scripted reply: a tree request would run the mock dry.
            let mock = MockGraph::new(vec![(200, None, r#"{"value":[]}"#)]);
            let be = backend(mock.clone());
            be.list_inbox("row-1", &ListFilter { folder: MailFolder::Named(want.into()), ..Default::default() }, 5)
                .expect("list");
            assert!(mock.seen()[0].url.contains(&format!("/me/mailFolders/{id}/messages")), "{want}");
        }
    }

    #[test]
    fn the_folder_tree_follows_next_links_on_the_graph_base_only() {
        let next = format!("{}/me/mailFolders?$skiptoken=P2", graph_base());
        let page1 = serde_json::json!({
            "value": [{"id": "ID-INBOX", "displayName": "Inbox", "childFolderCount": 0}],
            "@odata.nextLink": next,
        })
        .to_string();
        let page2 = folder_page(&[("ID-Q", "Quotes", 0)]);
        let mock = MockGraph::new(vec![(200, None, &page1), (200, None, &page2), (200, None, r#"{"value":[]}"#)]);
        let be = backend(mock.clone());
        be.list_inbox("row-1", &ListFilter { folder: MailFolder::Named("Quotes".into()), ..Default::default() }, 5)
            .expect("list");
        let seen = mock.seen();
        assert_eq!(seen[1].url, next);
        assert!(seen[2].url.contains("/me/mailFolders/ID-Q/messages"), "{}", seen[2].url);

        // A next link to another host is never followed.
        let page1 = serde_json::json!({
            "value": [{"id": "ID-INBOX", "displayName": "Inbox", "childFolderCount": 0}],
            "@odata.nextLink": "https://elsewhere.example/me/mailFolders?$skiptoken=P2",
        })
        .to_string();
        let mock = MockGraph::new(vec![(200, None, &page1)]);
        let be = backend(mock.clone());
        let err = be
            .list_inbox("row-1", &ListFilter { folder: MailFolder::Named("Quotes".into()), ..Default::default() }, 5)
            .expect_err("not followed");
        // The list is short, so it isn't offered as the whole mailbox.
        assert!(matches!(&err, ListError::Usage(h) if h.contains("not the whole mailbox")), "{err:?}");
        assert_eq!(mock.seen().len(), 1);
    }

    #[test]
    fn move_and_rename_find_a_child_folder() {
        let top = folder_page(&[("ID-INBOX", "Inbox", 1)]);
        let kids = folder_page(&[("ID-Q", "Quotes", 0)]);
        let mock = MockGraph::new(vec![(200, None, &top), (200, None, &kids), (200, None, "{}")]);
        let be = backend(mock.clone());
        let out = be.move_message("row-1", "graph:AAA", &MailFolder::Named("quotes".into())).expect("move");
        let seen = mock.seen();
        assert_eq!(seen[2].body.as_ref().unwrap()["destinationId"], "ID-Q");
        assert_eq!(out.folder.as_deref(), Some("Inbox/Quotes"));

        let mock = MockGraph::new(vec![(200, None, &top), (200, None, &kids), (200, None, "{}")]);
        let be = backend(mock.clone());
        be.folder_rename("row-1", "Inbox/Quotes", "Offers").expect("rename");
        let seen = mock.seen();
        assert_eq!(seen[2].method, GraphMethod::Patch);
        assert!(seen[2].url.ends_with("/me/mailFolders/ID-Q"), "{}", seen[2].url);
    }

    #[test]
    fn folder_list_shows_nested_folders_by_path() {
        let top = folder_page(&[("ID-INBOX", "Inbox", 1), ("ID-ARCH", "Archive", 0)]);
        let kids = folder_page(&[("ID-Q", "Quotes", 1)]);
        let grandkids = folder_page(&[("ID-Q24", "2024", 0)]);
        let mock = MockGraph::new(vec![(200, None, &top), (200, None, &kids), (200, None, &grandkids)]);
        let be = backend(mock);
        let names = be.folder_list("row-1").expect("list");
        assert_eq!(
            names,
            vec!["Inbox".to_string(), "Inbox/Quotes".to_string(), "Inbox/Quotes/2024".to_string(), "Archive".to_string()]
        );
    }

    // ── the every-folder search (0.47.6) ──

    #[test]
    fn an_every_folder_search_spans_the_mailbox_and_names_each_folder() {
        let found = r#"{"value":[
            {"id":"M1","subject":"Quote 1142","receivedDateTime":"2026-12-01T10:00:00Z","isRead":false,
             "hasAttachments":false,"parentFolderId":"ID-Q",
             "from":{"emailAddress":{"address":"sales@example.net"}}},
            {"id":"M2","subject":"Re: quote","receivedDateTime":"2026-12-01T09:00:00Z","isRead":true,
             "hasAttachments":false,"parentFolderId":"ID-INBOX",
             "from":{"emailAddress":{"address":"me@example.com"}}}
        ]}"#;
        let top = folder_page(&[("ID-INBOX", "Inbox", 1)]);
        let kids = folder_page(&[("ID-Q", "Quotes", 0)]);
        let mock = MockGraph::new(vec![(200, None, found), (200, None, &top), (200, None, &kids)]);
        let be = backend(mock.clone());
        let f = ListFilter { query: Some("quote".into()), folder: MailFolder::All, ..Default::default() };
        let out = be.list_inbox("row-1", &f, 10).expect("search");
        let seen = mock.seen();
        assert!(seen[0].url.contains("/me/messages?"), "every folder, not one: {}", seen[0].url);
        assert!(!seen[0].url.contains("/mailFolders/"), "{}", seen[0].url);
        assert!(seen[0].url.contains("$search="), "{}", seen[0].url);
        assert!(seen[0].url.contains("parentFolderId"), "{}", seen[0].url);
        assert_eq!(out[0].folder.as_deref(), Some("Inbox/Quotes"));
        assert_eq!(out[1].folder.as_deref(), Some("Inbox"));
    }

    #[test]
    fn an_every_folder_search_with_no_hits_reads_no_folder_tree() {
        let mock = MockGraph::new(vec![(200, None, r#"{"value":[]}"#)]);
        let be = backend(mock.clone());
        let f = ListFilter { query: Some("nothing".into()), folder: MailFolder::All, ..Default::default() };
        assert!(be.list_inbox("row-1", &f, 10).expect("search").is_empty());
        assert_eq!(mock.seen().len(), 1);
    }

    #[test]
    fn a_one_folder_list_names_no_folder() {
        let reply = r#"{"value":[{"id":"AAA","subject":"Hi","receivedDateTime":"2026-07-08T10:15:00Z","isRead":true,
            "from":{"emailAddress":{"address":"noreply@github.com"}}}]}"#;
        let mock = MockGraph::new(vec![(200, None, reply)]);
        let be = backend(mock.clone());
        let out = be.list_inbox("row-1", &ListFilter::default(), 5).expect("list");
        assert_eq!(out[0].folder, None);
        assert!(!mock.seen()[0].url.contains("parentFolderId"));
    }

    #[test]
    fn every_folder_is_not_a_move_destination() {
        let mock = MockGraph::new(vec![]);
        let be = backend(mock.clone());
        let err = be.move_message("row-1", "graph:AAA", &MailFolder::All).expect_err("not a destination");
        assert!(matches!(err, ListError::Usage(_)), "{err:?}");
        assert!(mock.seen().is_empty());
    }

    // ── review fixes: a write never claims success it didn't have, and
    //    a short folder list never picks a destination ──

    /// No write request among what the mock saw.
    fn no_write(mock: &MockGraph) -> bool {
        mock.seen().iter().all(|s| s.method == GraphMethod::Get)
    }

    #[test]
    fn a_move_to_a_folder_gone_since_the_lookup_fails_naming_it_as_typed() {
        let tree = folder_page(&[("ID-INBOX", "Inbox", 0), ("ID-Q", "Quotes", 0)]);
        let after = folder_page(&[("ID-INBOX", "Inbox", 0)]);
        let gone = r#"{"error":{"code":"ErrorItemNotFound","message":"not found"}}"#;
        let mock = MockGraph::new(vec![(200, None, &tree), (404, None, gone), (200, None, &after)]);
        let be = backend(mock.clone());
        let err = be.move_message("row-1", "graph:AAA", &MailFolder::Named("quotes".into())).expect_err("404 is no move");
        let text = err.to_string();
        assert!(text.contains("'quotes'") && text.contains("Inbox"), "{text}");
        let posts = mock.seen().iter().filter(|s| s.method == GraphMethod::Post).count();
        assert_eq!(posts, 1, "the move is never sent again");
    }

    #[test]
    fn a_move_of_a_message_gone_meanwhile_fails() {
        let tree = folder_page(&[("ID-Q", "Quotes", 0)]);
        let gone = r#"{"error":{"code":"ErrorItemNotFound","message":"not found"}}"#;
        let mock = MockGraph::new(vec![(200, None, &tree), (404, None, gone), (200, None, &tree)]);
        let be = backend(mock.clone());
        let err = be.move_message("row-1", "graph:AAA", &MailFolder::Named("Quotes".into())).expect_err("404 is no move");
        assert!(err.to_string().contains("no such message"), "{err}");
        // A well-known destination: the same, with no folder lookup.
        let mock = MockGraph::new(vec![(404, None, gone)]);
        let be = backend(mock.clone());
        assert!(be.archive_message("row-1", "graph:AAA").is_err());
        assert_eq!(mock.seen().len(), 1);
    }

    #[test]
    fn a_rename_of_a_folder_gone_since_the_lookup_fails() {
        let tree = folder_page(&[("ID-INBOX", "Inbox", 0), ("ID-Q", "Quotes", 0)]);
        let after = folder_page(&[("ID-INBOX", "Inbox", 0)]);
        let mock = MockGraph::new(vec![(200, None, &tree), (404, None, "{}"), (200, None, &after)]);
        let be = backend(mock.clone());
        let err = be.folder_rename("row-1", "Quotes", "Offers").expect_err("404 is no rename");
        let text = err.to_string();
        assert!(text.contains("'Quotes'") && text.contains("Inbox"), "{text}");
        let patches = mock.seen().iter().filter(|s| s.method == GraphMethod::Patch).count();
        assert_eq!(patches, 1, "the rename is never sent again");
    }

    #[test]
    fn an_every_folder_search_answered_404_is_a_failed_search() {
        let mock = MockGraph::new(vec![(404, None, "{}")]);
        let be = backend(mock);
        let f = ListFilter { query: Some("quote".into()), folder: MailFolder::All, ..Default::default() };
        assert!(be.list_inbox("row-1", &f, 10).is_err(), "not zero hits");
    }

    #[test]
    fn overflow_hiding_a_second_folder_by_the_name_is_no_rename() {
        // 1000 folders read (the limit), the last named Quotes; another
        // Quotes sits on the next page, unread.
        let mut first: Vec<(String, String, u32)> = (0..999).map(|i| (format!("ID-{i}"), format!("F{i}"), 0)).collect();
        first.push(("ID-Q1".into(), "Quotes".into(), 0));
        let value: Vec<serde_json::Value> = first
            .iter()
            .map(|(id, n, k)| serde_json::json!({"id": id, "displayName": n, "childFolderCount": k}))
            .collect();
        let page1 = serde_json::json!({ "value": value, "@odata.nextLink": format!("{}/me/mailFolders?$skiptoken=P2", graph_base()) }).to_string();
        let mock = MockGraph::new(vec![(200, None, &page1)]);
        let be = backend(mock.clone());
        let err = be.folder_rename("row-1", "Quotes", "Offers").expect_err("not proven unique");
        assert!(err.to_string().contains("Inbox/Quotes") || err.to_string().contains("whole path"), "{err}");
        assert!(no_write(&mock), "{:?}", mock.seen());
        let mock = MockGraph::new(vec![(200, None, &page1)]);
        let be = backend(mock.clone());
        assert!(be.move_message("row-1", "graph:AAA", &MailFolder::Named("Quotes".into())).is_err());
        assert!(no_write(&mock), "{:?}", mock.seen());
    }

    #[test]
    fn a_missing_child_page_is_no_move_by_name_but_a_whole_path_still_moves() {
        let top = folder_page(&[("ID-INBOX", "Inbox", 1), ("ID-ARCH", "Archive", 1)]);
        let arch = folder_page(&[("ID-QA", "Quotes", 0)]);
        // Inbox's children answer 404: a Quotes there could be unread.
        let mock = MockGraph::new(vec![(200, None, &top), (404, None, "{}"), (200, None, &arch)]);
        let be = backend(mock.clone());
        assert!(be.move_message("row-1", "graph:AAA", &MailFolder::Named("Quotes".into())).is_err());
        assert!(no_write(&mock), "{:?}", mock.seen());
        let mock = MockGraph::new(vec![(200, None, &top), (404, None, "{}"), (200, None, &arch), (200, None, "{}")]);
        let be = backend(mock.clone());
        be.move_message("row-1", "graph:AAA", &MailFolder::Named("Archive/Quotes".into())).expect("a whole path is unique");
        assert_eq!(mock.seen()[3].body.as_ref().unwrap()["destinationId"], "ID-QA");
    }

    #[test]
    fn an_empty_page_that_repeats_its_next_link_ends_and_writes_nothing() {
        let link = format!("{}/me/mailFolders?$skiptoken=SAME", graph_base());
        let page = serde_json::json!({ "value": [], "@odata.nextLink": link }).to_string();
        // Two scripted replies: a third request would run the mock dry.
        let mock = MockGraph::new(vec![(200, None, &page), (200, None, &page)]);
        let be = backend(mock.clone());
        assert!(be.folder_rename("row-1", "Quotes", "Offers").is_err());
        assert!(no_write(&mock));
        assert_eq!(mock.seen().len(), 2);
    }

    #[test]
    fn new_next_links_forever_stop_at_the_page_cap() {
        let pages: Vec<String> = (0..400)
            .map(|i| {
                serde_json::json!({ "value": [], "@odata.nextLink": format!("{}/me/mailFolders?$skiptoken=T{i}", graph_base()) })
                    .to_string()
            })
            .collect();
        let mock = MockGraph::new(pages.iter().map(|p| (200, None, p.as_str())).collect());
        let be = backend(mock.clone());
        assert!(be.folder_rename("row-1", "Quotes", "Offers").is_err());
        assert!(no_write(&mock));
        assert!(mock.seen().len() <= 200, "{} requests", mock.seen().len());
    }

    #[test]
    fn a_well_known_name_is_never_renamed_even_beside_a_custom_folder_of_that_name() {
        // "Sent" is Microsoft 365's own Sent Items; a custom Projects/Sent
        // shares the word. No lookup, no PATCH.
        let mock = MockGraph::new(vec![]);
        let be = backend(mock.clone());
        assert!(be.folder_rename("row-1", "Sent", "Old sent").is_err());
        assert!(mock.seen().is_empty(), "{:?}", mock.seen());
        // The custom one by its path is renamed.
        let top = folder_page(&[("ID-SENT", "Sent Items", 0), ("ID-P", "Projects", 1)]);
        let kids = folder_page(&[("ID-PS", "Sent", 0)]);
        let mock = MockGraph::new(vec![(200, None, &top), (200, None, &kids), (200, None, "{}")]);
        let be = backend(mock.clone());
        be.folder_rename("row-1", "Projects/Sent", "Shipped").expect("rename");
        assert!(mock.seen()[2].url.ends_with("/me/mailFolders/ID-PS"), "{}", mock.seen()[2].url);
    }

    #[test]
    fn an_every_folder_result_in_a_folder_not_listed_says_so() {
        let found = r#"{"value":[
            {"id":"M1","subject":"Quote","receivedDateTime":"2026-12-01T10:00:00Z","isRead":false,
             "parentFolderId":"ID-HIDDEN","from":{"emailAddress":{"address":"a@example.net"}}}]}"#;
        let top = folder_page(&[("ID-INBOX", "Inbox", 0)]);
        let mock = MockGraph::new(vec![(200, None, found), (200, None, &top)]);
        let be = backend(mock);
        let f = ListFilter { query: Some("quote".into()), folder: MailFolder::All, ..Default::default() };
        let out = be.list_inbox("row-1", &f, 10).expect("search");
        assert_eq!(out[0].folder.as_deref(), Some("(folder not found)"));
    }

    #[test]
    fn next_links_are_followed_only_on_the_graph_base() {
        let base = "https://graph.microsoft.com/v1.0";
        assert!(on_graph_base("https://graph.microsoft.com/v1.0/me/mailFolders?$skiptoken=1", base));
        assert!(on_graph_base("https://GRAPH.microsoft.com:443/v1.0/me/mailFolders?x=1", base));
        assert!(!on_graph_base("https://graph.microsoft.com.evil.example/v1.0/me", base));
        assert!(!on_graph_base("https://user@graph.microsoft.com/v1.0/me", base));
        assert!(!on_graph_base("https://graph.microsoft.com/beta/me", base));
        assert!(!on_graph_base("http://graph.microsoft.com/v1.0/me", base));
        assert!(!on_graph_base("not a url", base));
    }

    #[test]
    fn a_folder_matches_by_id_and_by_a_path_with_spaces_around_its_slash() {
        let tree = FolderTree {
            folders: vec![
                GraphFolder { id: "ID-S".into(), name: "Sales / Quotes".into(), path: "Sales / Quotes".into() },
                GraphFolder { id: "ID-I".into(), name: "Inbox".into(), path: "Inbox".into() },
            ],
            incomplete: None,
        };
        assert_eq!(match_folder(&tree, "ID-I").expect("by id"), 1);
        // A bare name that is both a top-level path and a nested name is
        // one name two folders share.
        let both = FolderTree {
            folders: vec![
                GraphFolder { id: "ID-Q".into(), name: "Quotes".into(), path: "Quotes".into() },
                GraphFolder { id: "ID-AQ".into(), name: "Quotes".into(), path: "Archive/Quotes".into() },
            ],
            incomplete: None,
        };
        assert!(matches!(match_folder(&both, "Quotes"), Err(ListError::Usage(ref h)) if h.contains("\"/Quotes\"")));
        assert_eq!(match_folder(&both, "Archive/Quotes").expect("by path"), 1);
        // A leading slash anchors at the top: the top-level Quotes, also
        // on a short list.
        assert_eq!(match_folder(&both, "/Quotes").expect("anchored"), 0);
        let short = FolderTree { incomplete: Some("a child page answered not found".into()), ..both };
        assert_eq!(match_folder(&short, "/Quotes").expect("anchored on a short list"), 0);
        assert!(match_folder(&short, "Quotes").is_err());
        // A typed path that isn't on a short list: no "Inbox/Inbox/..." hint.
        let err = match_folder(&short, "Inbox/Missing").expect_err("not read");
        assert!(!err.to_string().contains("Inbox/Inbox"), "{err}");
        assert_eq!(match_folder(&tree, "Sales / Quotes").expect("as listed"), 0);
        assert_eq!(match_folder(&tree, "sales/quotes").expect("tidied"), 0);
    }
}
