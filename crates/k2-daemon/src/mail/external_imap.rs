//! S9 production [`ImapOps`] — the ONLY module that speaks IMAP wire
//! protocol (PRD §17.5). Everything above talks to the
//! [`crate::mail::external::ImapOps`] trait; everything below is the
//! `imap` 3.x crate over rustls (TLS verification ALWAYS on — there is
//! no code path that relaxes it; the schema's `tls` CHECK admits only
//! `implicit-tls`/`starttls`, and the test-only plaintext constructor
//! is `#[cfg(test)]` for the loopback mock).
//!
//! ⚠ LIVE-BOX functions (genuinely-uncertain live-server behavior —
//! verify against real providers on a live box before trusting edge
//! cases):
//!   1. [`survey_folders`] — whether SPECIAL-USE attributes ride a
//!      plain `LIST` varies (Gmail: yes; some Dovecot configs: only
//!      with `RETURN (SPECIAL-USE)`), and non-ASCII folder names
//!      arrive modified-UTF-7-encoded (we match them verbatim, no
//!      decode in V1 — the classic Gmail "[Gmail]/Drafts" naming is
//!      covered by the fallback list either way).
//!   2. [`build_search_query`] — non-ASCII SEARCH strings ride as
//!      UTF-8 inside a quoted string (RFC 6855 servers accept it;
//!      strict RFC 3501 servers may error — the route surfaces that
//!      error verbatim rather than silently dropping the filter).
//!   3. S11 management ops ([`manage_on_session`]) — move/archive/delete
//!      use RFC 6851 `UID MOVE`; a server WITHOUT the MOVE extension
//!      errors loudly (NO COPY+EXPUNGE fallback, so K2 NEVER expunges —
//!      DELETE is always a move to Trash). Archive/Trash SPECIAL-USE
//!      detection shares the UTF-7 / SPECIAL-USE-variance caveats of #1.
//!   4. O2 Gmail [`xoauth2_authenticate`] — SASL `XOAUTH2` login for
//!      `auth_kind='oauth'` rows. Google does NOT report a rejected
//!      token as a normal `NO`: it sends a base64-JSON error blob on a
//!      `+` continuation, expects an empty response, THEN sends the
//!      tagged `NO`. This one function isolates the AUTHENTICATE
//!      conversation AND that error classification, mapping a
//!      token-rejection to a clear "re-link needed" so a stale token
//!      never reads as "connected". The token / SASL string is NEVER
//!      logged or placed in any error.
//!
//! Session hygiene: one short-lived connection per operation (connect
//! → LOGIN → work → LOGOUT). External inboxes are polled at human
//! cadence (a `wait` loop is 2 s against the LOCAL server but external
//! reads are request-scoped), so connection reuse is a V2 concern.
//! Error strings surface transport/server text only — never
//! credentials, never message bodies (pre-mortem #16).

use crate::mail::external::{
    self, ConnectCheck, ImapOps, ManageOp, RawEmail, TLS_IMPLICIT, TLS_STARTTLS,
};
use crate::mail::jmap::{EmailSummary, MailAddr};
use crate::mail::messages::{ListError, ListFilter, MailFolder, ManageOutcome};
use crate::mail::oauth::{OauthProvider, ReqwestHttp};
#[cfg(test)]
use crate::mail::oauth;
use crate::mail::secrets::FileSecretStore;
use imap::types::{Flag, Name};
use crate::mail::imap_tls::{self, ImapTlsMode};
use imap_proto::types::NameAttribute;
use k2_core::db::schema::MailExternalInbox;
use mail_parser::MessageParser;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub type ImapSession = imap::Session<imap::Connection>;

pub struct RealImapOps;

fn imap_err(what: &str, e: impl std::fmt::Display) -> String {
    format!("{what}: {e}")
}

/// Connect per the row's TLS kind, through [`imap_tls`] (rustls with
/// full certificate and name verification against the system's roots,
/// connect and read/write timeouts on every connection). There is no
/// plaintext arm (the 0074 CHECK makes any other value unreachable; fail
/// loud if the impossible happens). With a `permit`, the socket is handed
/// to the guard so a stuck session can be shut from outside.
fn connect(
    inbox: &MailExternalInbox,
    permit: Option<&crate::mail::imap_guard::Permit>,
) -> Result<imap::Client<imap::Connection>, String> {
    let dialed = match plaintext_stub_connect(inbox) {
        Some(plain) => plain?,
        None => {
            let mode = match inbox.tls.as_str() {
                TLS_IMPLICIT => ImapTlsMode::Implicit,
                TLS_STARTTLS => ImapTlsMode::StartTls,
                other => return Err(format!("unsupported tls kind '{other}' (schema drift?)")),
            };
            imap_tls::open(inbox.host.as_str(), inbox.port as u16, mode)
                .map_err(|e| imap_err("connect", e))?
        }
    };
    if let Some(permit) = permit {
        permit.attach(dialed.socket).map_err(|e| imap_err("connect", e))?;
    }
    Ok(dialed.client)
}

/// Test-only plaintext connect for the scripted loopback mock — the
/// mock can't terminate TLS, and the point of the test is the IMAP
/// conversation, not the handshake. Same dial and timeouts as production.
/// Never compiled into production.
#[cfg(test)]
fn connect_plaintext_for_test(
    host: &str,
    port: u16,
) -> Result<imap::Client<imap::Connection>, String> {
    imap_tls::open_plaintext(host, port, imap_tls::Timeouts::DEFAULT)
        .map(|d| d.client)
        .map_err(|e| imap_err("connect", e))
}

/// Test-only: a loopback stub registered in [`plaintext_ports`] is reached
/// in plaintext, under [`stub_timeouts`] when the test set them. A release
/// build has no such door.
#[cfg(test)]
fn plaintext_stub_connect(inbox: &MailExternalInbox) -> Option<Result<imap_tls::Dialed, String>> {
    let port = inbox.port as u16;
    let registered = plaintext_ports().lock().unwrap_or_else(|p| p.into_inner()).contains(&port);
    if inbox.host != "127.0.0.1" || !registered {
        return None;
    }
    let t = stub_timeouts()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&port)
        .copied()
        .unwrap_or_default();
    Some(imap_tls::open_plaintext("127.0.0.1", port, t).map_err(|e| imap_err("connect", e)))
}

#[cfg(not(test))]
fn plaintext_stub_connect(_inbox: &MailExternalInbox) -> Option<Result<imap_tls::Dialed, String>> {
    None
}

/// Test-only: loopback ports whose stub IMAP server speaks plaintext, so
/// a test can drive the real [`login`] (session cap, cool-down).
#[cfg(test)]
pub(crate) fn plaintext_ports() -> &'static Mutex<std::collections::HashSet<u16>> {
    static PORTS: OnceLock<Mutex<std::collections::HashSet<u16>>> = OnceLock::new();
    PORTS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// Test-only: shorter timeouts for a stub port in [`plaintext_ports`], so
/// a timeout test takes seconds, not minutes.
#[cfg(test)]
pub(crate) fn stub_timeouts() -> &'static Mutex<HashMap<u16, imap_tls::Timeouts>> {
    static T: OnceLock<Mutex<HashMap<u16, imap_tls::Timeouts>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A session that holds its place under the per-inbox cap
/// ([`crate::mail::imap_guard`]) until it is dropped.
pub type GuardedSession = crate::mail::imap_guard::Guarded<ImapSession>;

/// The SINGLE auth point for every read/draft/manage op. First the
/// per-inbox guard (0.46.17): no login during a provider cool-down, and at
/// most `MAX_SESSIONS_PER_INBOX` sessions at once (a call past that
/// queues briefly, then answers `inbox_busy`). A refused login is recorded
/// on the row (`needs re-link`) and fed to the guard. The connection times
/// out ([`imap_tls::IO_TIMEOUT`]); a timed-out session fails every later
/// command at once, so the caller's error path drops it and frees the place.
fn login(inbox: &MailExternalInbox, password: &str) -> Result<GuardedSession, String> {
    let permit = crate::mail::imap_guard::acquire(&inbox.id)?;
    let session = login_on(inbox, password, Some(&permit))?;
    Ok(crate::mail::imap_guard::Guarded::new(session, permit))
}

/// [`login`] without a place under the cap (the mail watcher's one
/// long-lived session), still never during a cool-down.
fn login_now(inbox: &MailExternalInbox, password: &str) -> Result<ImapSession, String> {
    login_on(inbox, password, None)
}

fn login_on(
    inbox: &MailExternalInbox,
    password: &str,
    permit: Option<&crate::mail::imap_guard::Permit>,
) -> Result<ImapSession, String> {
    crate::mail::imap_guard::check_cooldown(&inbox.id)?;
    match login_inner(inbox, password, permit) {
        Ok(s) => {
            crate::mail::imap_guard::note_success(&inbox.id);
            Ok(s)
        }
        Err(e) => {
            let e = crate::mail::relink::explain_xoauth2_refusal(&inbox.id, e);
            crate::mail::relink::note_login_failure(&inbox.id, &e);
            Err(e)
        }
    }
}

/// Two branches (O2): an `auth_kind='oauth'` row authenticates with SASL
/// XOAUTH2 against a freshly-minted access token; every other row keeps
/// the EXACT app-password `LOGIN` path, byte-for-byte unchanged. The oauth
/// columns live off the [`MailExternalInbox`] struct, so one raw-SQL read
/// decides the branch.
fn login_inner(
    inbox: &MailExternalInbox,
    password: &str,
    permit: Option<&crate::mail::imap_guard::Permit>,
) -> Result<ImapSession, String> {
    let auth = external::read_oauth_fields(&inbox.id)?;
    if auth.auth_kind == external::AUTH_OAUTH {
        return oauth_login(inbox, &auth, permit);
    }
    let client = connect(inbox, permit)?;
    // The error path carries the SERVER's text (never the password —
    // imap's ValidateError exposes only an offending char).
    client
        .login(&inbox.username, password)
        .map_err(|(e, _client)| imap_err("login", e))
}

/// C22 imapsync: FETCH RFC822 from INBOX on a remote IMAP host.
/// TLS verification always on (implicit TLS). Password never logged.
pub fn fetch_all_rfc822(
    host: &str,
    port: u16,
    user: &str,
    password: &str,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let client = imap_tls::connect(host, port, ImapTlsMode::Implicit)
        .map_err(|e| imap_err("connect", e))?;
    let mut session = client
        .login(user, password)
        .map_err(|(e, _)| imap_err("login", e))?;
    session
        .select("INBOX")
        .map_err(|e| imap_err("select INBOX", e))?;
    let uids = session
        .uid_search("ALL")
        .map_err(|e| imap_err("search", e))?;
    let mut out = Vec::new();
    for uid in uids {
        let fetches = session
            .uid_fetch(uid.to_string(), "RFC822")
            .map_err(|e| imap_err("fetch", e))?;
        for f in fetches.iter() {
            if let Some(body) = f.body() {
                out.push((format!("uid-{uid}"), body.to_vec()));
            }
        }
    }
    let _ = session.logout();
    Ok(out)
}

/// The OAuth (Gmail XOAUTH2) login branch. Mint/refresh a fresh access
/// token via the O1 engine, persist the (possibly refreshed) expiry back
/// to the row, then authenticate with SASL XOAUTH2. Only Gmail rides the
/// IMAP transport — Microsoft is Graph-only (O3), so a `microsoft`/other
/// provider here is a loud config error, never a silent password
/// fallthrough. The token is fetched fresh EVERY login (the O1 engine
/// reuses it when still valid) and NEVER logged.
fn oauth_login(
    inbox: &MailExternalInbox,
    auth: &external::OauthFields,
    permit: Option<&crate::mail::imap_guard::Permit>,
) -> Result<ImapSession, String> {
    let provider_str = auth.provider.as_deref().unwrap_or("");
    let provider = OauthProvider::from_str(provider_str).ok_or_else(|| {
        format!(
            "inbox {} is oauth but its provider '{provider_str}' is not recognized \
             — re-link this inbox",
            inbox.id
        )
    })?;
    if provider != OauthProvider::Gmail {
        // Microsoft (and any future non-IMAP vendor) does NOT use this
        // transport — Graph is a peer backend (O3). Fail loud rather
        // than attempt an IMAP login the vendor won't honor.
        return Err(format!(
            "provider '{provider_str}' does not use IMAP — Microsoft mail is served over \
             Graph, not this XOAUTH2 path"
        ));
    }

    // O1 engine: fresh access token (refreshing within the 60s skew),
    // via the production vault + HTTP client. `now` is injected into the
    // engine; here it is the wall clock.
    // MCS1: minted by the client that linked the row; the refreshed expiry
    // and granted scopes are persisted inside `fresh_access_token`.
    let secrets = FileSecretStore::default();
    let http = ReqwestHttp::default();
    let now = chrono::Utc::now().timestamp();
    let access_token = external::fresh_access_token(
        &inbox.id,
        provider,
        auth.token_expires_at,
        &secrets,
        &http,
        now,
    )?;

    let client = connect(inbox, permit)?;
    xoauth2_authenticate(client, &inbox.username, &access_token)
}

// ── ⚠ LIVE-BOX #4: SASL XOAUTH2 auth + Google continuation-error class ──

/// The exact SASL XOAUTH2 initial-response STRING (pre-base64):
/// `user=<user>\x01auth=Bearer <token>\x01\x01` (`\x01` = ^A, `0x01`).
/// The `imap` crate base64-encodes the [`imap::Authenticator::process`]
/// return, so this raw string is what the encoder receives — matching
/// `base64("user=" + user + ^A + "auth=Bearer " + token + ^A + ^A)`
/// (prd §5a). NEVER logged.
fn sasl_xoauth2_init(username: &str, access_token: &str) -> String {
    format!("user={username}\x01auth=Bearer {access_token}\x01\x01")
}

/// A stateful SASL XOAUTH2 authenticator. The `imap` crate calls
/// [`process`](imap::Authenticator::process) once per server `+`
/// continuation with the base64-DECODED challenge and base64-encodes the
/// return. XOAUTH2 has exactly one client message — the init string — so
/// the FIRST call yields it. Google's twist (⚠ LIVE-BOX): on a REJECTED
/// token it does not answer `NO`; it sends the error as a base64-JSON
/// blob on a SECOND `+` continuation and expects an empty response
/// before the tagged `NO`. Any call after the first captures that blob
/// (no token in it) for classification and answers empty.
struct XOAuth2Authenticator {
    init: String,
    sent_init: std::cell::Cell<bool>,
    error_challenge: std::cell::RefCell<Option<Vec<u8>>>,
}

impl XOAuth2Authenticator {
    fn new(username: &str, access_token: &str) -> Self {
        Self {
            init: sasl_xoauth2_init(username, access_token),
            sent_init: std::cell::Cell::new(false),
            error_challenge: std::cell::RefCell::new(None),
        }
    }
}

impl imap::Authenticator for XOAuth2Authenticator {
    type Response = Vec<u8>;
    fn process(&self, challenge: &[u8]) -> Vec<u8> {
        if !self.sent_init.get() {
            self.sent_init.set(true);
            self.init.clone().into_bytes()
        } else {
            // A continuation AFTER the init = Google's XOAUTH2 error blob
            // (base64-JSON, e.g. {"status":"400",...} — carries no
            // token). Capture it, answer empty; the server then sends the
            // tagged NO which the crate surfaces as an error.
            *self.error_challenge.borrow_mut() = Some(challenge.to_vec());
            Vec::new()
        }
    }
}

/// Authenticate an already-connected client with SASL XOAUTH2 and
/// classify Google's continuation-error surface. On a token rejection
/// (the error blob captured above) return a clear RE-LINK message so a
/// stale/revoked token surfaces as an error, never as "connected". The
/// access token and SASL string never appear in the returned error.
fn xoauth2_authenticate(
    client: imap::Client<imap::Connection>,
    username: &str,
    access_token: &str,
) -> Result<ImapSession, String> {
    let auth = XOAuth2Authenticator::new(username, access_token);
    match client.authenticate("XOAUTH2", &auth) {
        Ok(session) => Ok(session),
        Err((e, _client)) => {
            if let Some(blob) = auth.error_challenge.borrow().as_ref() {
                Err(xoauth2_rejection_message(blob))
            } else {
                // No error blob → a transport/protocol failure, not a
                // token rejection. Surface the server/transport text
                // (never a token — the imap error carries neither the
                // SASL string nor the token).
                Err(imap_err("XOAUTH2", e))
            }
        }
    }
}

/// Turn Google's base64-JSON XOAUTH2 error blob (already base64-DECODED
/// by the imap crate) into a re-link instruction. The blob carries a
/// `status` (e.g. `"400"`) but NO token; we surface only the status for
/// diagnostics and a fixed re-link hint.
fn xoauth2_rejection_message(blob: &[u8]) -> String {
    let status = std::str::from_utf8(blob)
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| {
            v.get("status")
                .and_then(|s| s.as_str().map(str::to_string).or_else(|| s.as_i64().map(|n| n.to_string())))
        });
    match status {
        Some(code) => format!(
            "Gmail rejected the OAuth access token (XOAUTH2 status {code}) — the inbox must be \
             re-linked (the token likely expired or was revoked)"
        ),
        None => "Gmail rejected the OAuth access token — the inbox must be re-linked (the token \
             likely expired or was revoked)"
            .to_string(),
    }
}

// ── ⚠ LIVE-BOX #1: folder survey (SPECIAL-USE via plain LIST) ───────────

/// `LIST "" *` → `(name, has \Drafts special-use)` pairs, feeding the
/// pure [`external::pick_drafts_folder`]. See the module-header
/// LIVE-BOX note on SPECIAL-USE and UTF-7 variance.
fn survey_folders(session: &mut ImapSession) -> Result<Vec<(String, bool)>, String> {
    let names = session
        .list(Some(""), Some("*"))
        .map_err(|e| imap_err("LIST", e))?;
    Ok(names
        .iter()
        .map(|n: &Name| {
            let drafts = n
                .attributes()
                .iter()
                .any(|a| matches!(a, NameAttribute::Drafts));
            (n.name().to_string(), drafts)
        })
        .collect())
}

/// `LIST "" *` → `(name, has \Junk special-use)` pairs, feeding the
/// pure [`external::pick_junk_folder`] and the `--folder` name match.
/// Same LIVE-BOX caveats as [`survey_folders`] (SPECIAL-USE + UTF-7).
fn survey_read_folders(session: &mut ImapSession) -> Result<Vec<(String, bool)>, String> {
    let names = session
        .list(Some(""), Some("*"))
        .map_err(|e| imap_err("LIST", e))?;
    Ok(names
        .iter()
        .map(|n: &Name| {
            let junk = n
                .attributes()
                .iter()
                .any(|a| matches!(a, NameAttribute::Junk));
            (n.name().to_string(), junk)
        })
        .collect())
}

/// Resolve `filter.folder` to the mailbox name to SELECT. Inbox is the
/// literal `INBOX` (no LIST round trip). Junk/Named do ONE LIST and
/// match on `\Junk` special-use / name (case-insensitive); a miss is
/// [`ListError::UnknownFolder`] listing the real folders so the agent
/// can retry — never a silent fall-through to INBOX.
fn resolve_read_folder(
    session: &mut ImapSession,
    folder: &MailFolder,
) -> Result<String, ListError> {
    if let MailFolder::Inbox = folder {
        return Ok("INBOX".to_string());
    }
    if let MailFolder::All = folder {
        return resolve_every_folder(session).map(|(name, _)| name);
    }
    let folders = survey_read_folders(session)?;
    let names = || folders.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
    match folder {
        MailFolder::Inbox | MailFolder::All => unreachable!(),
        MailFolder::Junk => external::pick_junk_folder(&folders).ok_or_else(|| {
            ListError::UnknownFolder { requested: "junk".to_string(), available: names() }
        }),
        MailFolder::Named(want) => folders
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(want))
            .map(|(name, _)| name.clone())
            .ok_or_else(|| ListError::UnknownFolder {
                requested: want.clone(),
                available: names(),
            }),
    }
}

/// Where the every-folder search runs: IMAP has no search across
/// folders, so the server's `\All` folder (RFC 6154: Gmail's All Mail),
/// which holds every message. Without one, the Inbox, and `true`: only
/// the Inbox was searched (the answer says so, [`INBOX_ONLY_NOTE`]).
fn resolve_every_folder(session: &mut ImapSession) -> Result<(String, bool), ListError> {
    let all = manage_survey_special(session, |a| matches!(a, NameAttribute::All))?;
    Ok(match all.into_iter().find(|(_, is_all)| *is_all) {
        Some((name, _)) => (name, false),
        None => ("INBOX".to_string(), true),
    })
}

/// What an every-folder search on a linked inbox without an All Mail
/// folder says (it searched only the Inbox).
pub const INBOX_ONLY_NOTE: &str = "Only the Inbox was searched: this mailbox has no All Mail folder";

/// Resolve the drafts folder: the configured override must EXIST
/// (typo protection at add time); otherwise autodetect.
fn resolve_drafts_folder(
    session: &mut ImapSession,
    inbox: &MailExternalInbox,
) -> Result<Option<String>, String> {
    let folders = survey_folders(session)?;
    if let Some(want) = inbox.drafts_folder.as_deref() {
        return folders
            .iter()
            .find(|(name, _)| name == want)
            .map(|(name, _)| Some(name.clone()))
            .ok_or_else(|| {
                format!(
                    "the configured drafts folder '{want}' does not exist on the server \
                     (folders seen: {})",
                    folders
                        .iter()
                        .map(|(n, _)| n.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
    }
    Ok(external::pick_drafts_folder(&folders))
}

// ── ⚠ LIVE-BOX #2: SEARCH query building ────────────────────────────────

/// Escape into an IMAP quoted string: CR/LF stripped (command
/// injection), `\` and `"` escaped. Non-ASCII rides as UTF-8 — see the
/// module-header LIVE-BOX note.
fn imap_quote(s: &str) -> String {
    let cleaned: String = s.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    format!("\"{}\"", cleaned.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Unix seconds → the RFC 3501 date form (`8-Jul-2026`, English month
/// names — chrono's %b is locale-independent).
fn imap_date(unix: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(unix, 0)
        .unwrap_or_default()
        .format("%-d-%b-%Y")
        .to_string()
}

/// [`ListFilter`] → an RFC 3501 `UID SEARCH` query. `since` is
/// day-granular on the wire (SEARCH SINCE ignores the time) — the
/// route layer's `summary_matches` re-check keeps second precision,
/// same as it does over the JMAP backend.
pub fn build_search_query(filter: &ListFilter) -> String {
    let mut parts: Vec<String> = Vec::new();
    if filter.unread_only {
        parts.push("UNSEEN".to_string());
    }
    // SINCE is INTERNALDATE >= that DAY (RFC 3501 is day-granular — the
    // route's `summary_matches` keeps second precision). The wait grace
    // (`since_unix`) and the `--since` window collapse to the tighter
    // (later) lower bound.
    if let Some(after) = filter.since_unix.into_iter().chain(filter.after_unix).max() {
        parts.push(format!("SINCE {}", imap_date(after)));
    }
    // BEFORE is INTERNALDATE < that day — the `--before` upper bound.
    if let Some(before) = filter.before_unix {
        parts.push(format!("BEFORE {}", imap_date(before)));
    }
    if let Some(from) = filter.from.as_deref().filter(|s| !s.is_empty()) {
        parts.push(format!("FROM {}", imap_quote(from)));
    }
    if let Some(q) = filter.query.as_deref().filter(|s| !s.is_empty()) {
        // §11.1.8: query matches subject AND body → subject-OR-body.
        parts.push(format!("OR SUBJECT {} BODY {}", imap_quote(q), imap_quote(q)));
    }
    if parts.is_empty() {
        "ALL".to_string()
    } else {
        parts.join(" ")
    }
}

/// Sliding 30-day SEARCH window for linked IMAP list (D3). Applied
/// INSIDE [`list_inbox`], never by mutating the shared [`ListFilter`]
/// the hosted JMAP / Graph backends also see. `--since` stays on/after
/// through now; an open since older than 30 days is Usage (never a
/// silent +30d clip, never a 2017-through-today SEARCH).
pub const LINKED_LIST_WINDOW_SECS: i64 = 30 * 86400;
/// How far the clock may move between the route reading `now` (where a
/// relative `--since 30d` becomes a time) and the IMAP session reading it
/// again after its login. Without it `--since 30d` was refused whenever
/// the login crossed a second (agent feedback 112a5264).
const LINKED_WINDOW_CLOCK_SLACK_SECS: i64 = 600;

/// An open `--since` (no `--before`) is inside the 30-day window when its
/// UTC day is at most 30 days before today's (IMAP SEARCH SINCE is
/// day-granular, so that is the window the server searches: `--since
/// 30d` at any hour, and the date 30 days ago, are both in), or when it
/// is at most 30 days and the clock slack before `now`.
fn open_since_within_window(after: i64, now_unix: i64) -> bool {
    let days = now_unix.div_euclid(86_400) - after.div_euclid(86_400);
    days <= LINKED_LIST_WINDOW_SECS / 86_400
        || now_unix.saturating_sub(after) <= LINKED_LIST_WINDOW_SECS + LINKED_WINDOW_CLOCK_SLACK_SECS
}
const LINKED_SEARCH_UID_CAP: usize = 1000;
const LIST_FETCH_QUERY: &str = "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER])";

/// Bounds the IMAP SEARCH actually ran, plus whether we injected a
/// bound the caller did not set. JSON `searchWindow` on
/// `k2 mail messages` when at least one listed inbox is linked IMAP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkedSearchWindow {
    pub after_unix: i64,
    pub before_unix: Option<i64>,
    pub injected: bool,
}

impl LinkedSearchWindow {
    /// CLI/JSON hint names both calendar bounds (or "now" when IMAP
    /// BEFORE is omitted).
    pub fn hint(&self) -> String {
        let since = unix_ymd(self.after_unix);
        match self.before_unix {
            None if self.injected => format!(
                "searched last 30 days ({since} through now) — pass --since/--before to move the window"
            ),
            None => format!(
                "searched from {since} through now — pass --before to close a ≤30-day window"
            ),
            Some(before) => {
                let until = unix_ymd(before);
                if self.injected {
                    format!(
                        "searched from {since} through {until} — pass --since/--before to move the window"
                    )
                } else {
                    format!("searched from {since} through {until}")
                }
            }
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "since": unix_to_iso(self.after_unix),
            "before": self.before_unix.map(unix_to_iso),
            "injected": self.injected,
            "hint": self.hint(),
        })
    }
}

fn unix_to_iso(secs: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn unix_ymd(secs: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(secs, 0)
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string()
}

/// `--since DATE --before DATE+1month` example for the open-since Usage
/// hint (`2017-03-01` → `2017-04-01`).
fn example_before_one_month(after: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp(after, 0)
        .and_then(|d| d.checked_add_months(chrono::Months::new(1)))
        .unwrap_or_default()
        .format("%Y-%m-%d")
        .to_string()
}

fn open_since_too_long_hint(after: i64) -> String {
    let since = unix_ymd(after);
    let example_before = example_before_one_month(after);
    format!(
        "searched from {since} through now — pass --before within 30 days of --since \
         to close a ≤30-day window (example: --since {since} --before {example_before})"
    )
}

/// SEARCH keys (query/from/unread or any date). Offset-only is still
/// the unfiltered sequence-page path (D2).
fn filter_has_search_keys(filter: &ListFilter) -> bool {
    filter.unread_only
        || filter.query.as_deref().is_some_and(|s| !s.is_empty())
        || filter.from.as_deref().is_some_and(|s| !s.is_empty())
        || filter.since_unix.is_some()
        || filter.after_unix.is_some()
        || filter.before_unix.is_some()
}

/// D3 window for linked IMAP SEARCH. `Ok(None)` = skip D3 (`since_unix`
/// is wait, or the unfiltered sequence path). `--since` without
/// `--before` stays on/after through now when `now - since ≤ 30d`;
/// older than 30d (and both-bounds span > 30d) is [`ListError::Usage`]
/// — never a silent +30d clip.
pub fn linked_list_search_window(
    filter: &ListFilter,
    now_unix: i64,
) -> Result<Option<LinkedSearchWindow>, ListError> {
    // Wait (`k2 mail wait`) stamps `since_unix` — never 30d-cap it.
    if filter.since_unix.is_some() {
        return Ok(None);
    }
    if !filter_has_search_keys(filter) {
        return Ok(None);
    }
    match (filter.after_unix, filter.before_unix) {
        (None, None) => Ok(Some(LinkedSearchWindow {
            after_unix: now_unix.saturating_sub(LINKED_LIST_WINDOW_SECS),
            before_unix: None, // omit IMAP BEFORE (BEFORE today excludes today)
            injected: true,
        })),
        (Some(after), None) => {
            if !open_since_within_window(after, now_unix) {
                return Err(ListError::Usage(open_since_too_long_hint(after)));
            }
            Ok(Some(LinkedSearchWindow {
                after_unix: after,
                before_unix: None, // through now, including today
                injected: false,
            }))
        }
        (None, Some(before)) => Ok(Some(LinkedSearchWindow {
            after_unix: before.saturating_sub(LINKED_LIST_WINDOW_SECS),
            before_unix: Some(before),
            injected: true,
        })),
        (Some(after), Some(before)) => {
            if before.saturating_sub(after) > LINKED_LIST_WINDOW_SECS {
                return Err(ListError::Usage(format!(
                    "date window from {} through {} is longer than 30 days — \
                     narrow --since/--before (linked IMAP search is capped at 30 days)",
                    unix_ymd(after),
                    unix_ymd(before),
                )));
            }
            Ok(Some(LinkedSearchWindow {
                after_unix: after,
                before_unix: Some(before),
                injected: false,
            }))
        }
    }
}

/// IMAP sequence page, newest-first: seq 1 = oldest, `exists` = newest.
/// `exists=60000 offset=2000 limit=1` → `(58000, 58000)`.
pub(crate) fn linked_imap_sequence_page(
    exists: u32,
    offset: usize,
    limit: usize,
) -> Option<(u32, u32)> {
    if exists == 0 || limit == 0 || offset >= exists as usize {
        return None;
    }
    let hi = exists - offset as u32;
    let lo = hi.saturating_sub((limit as u32).saturating_sub(1)).max(1);
    Some((lo, hi))
}

fn sequence_set(lo: u32, hi: u32) -> String {
    if lo == hi {
        lo.to_string()
    } else {
        format!("{lo}:{hi}")
    }
}

/// [`list_on_session_scoped`] without the scope note.
fn list_on_session(
    session: &mut ImapSession,
    cache_key: &str,
    filter: &ListFilter,
    limit: usize,
    now_unix: i64,
) -> Result<Vec<EmailSummary>, ListError> {
    list_on_session_scoped(session, cache_key, filter, limit, now_unix).map(|(v, _)| v)
}

/// SELECT + sequence FETCH or windowed UID SEARCH. Tests drive this
/// over the plaintext loopback mock; production logs in/out around it.
/// The note: an every-folder search that could search only the Inbox
/// ([`INBOX_ONLY_NOTE`]), returned with the results.
fn list_on_session_scoped(
    session: &mut ImapSession,
    cache_key: &str,
    filter: &ListFilter,
    limit: usize,
    now_unix: i64,
) -> Result<(Vec<EmailSummary>, Option<String>), ListError> {
    // Usage (open --since older than 30d, span > 30d) before IMAP SEARCH.
    let window = linked_list_search_window(filter, now_unix)?;

    let (target, inbox_only) = match filter.folder {
        MailFolder::All => resolve_every_folder(session)?,
        _ => (resolve_read_folder(session, &filter.folder)?, false),
    };
    let note = inbox_only.then(|| INBOX_ONLY_NOTE.to_string());
    let mailbox = session.select(&target).map_err(|e| imap_err("SELECT", e))?;
    let uidvalidity = mailbox.uid_validity.unwrap_or(0);
    let exists = mailbox.exists;

    // The every-folder search names the folder it searched on each result.
    let found_in = (filter.folder == MailFolder::All).then(|| target.clone());
    let label = |mut v: Vec<EmailSummary>| {
        if let Some(f) = &found_in {
            for s in &mut v {
                s.folder = Some(f.clone());
            }
        }
        v
    };

    if !filter_has_search_keys(filter) {
        // D2: unfiltered list — sequence FETCH the newest page. No
        // SEARCH / UID SEARCH at all (UID SEARCH ALL on a 60k folder
        // is what this path exists to stop). Offset past exists is
        // empty, not the #38 engine error that SEARCH-empty used to
        // fire.
        let Some((lo, hi)) = linked_imap_sequence_page(exists, filter.offset, limit) else {
            return Ok((Vec::new(), note));
        };
        return fetch_summaries(
            session,
            cache_key,
            &target,
            uidvalidity,
            &sequence_set(lo, hi),
            false,
        )
        .map(|v| (label(v), note));
    }

    let mut search_filter = filter.clone();
    if let Some(win) = window {
        search_filter.after_unix = Some(win.after_unix);
        search_filter.before_unix = win.before_unix;
    }
    let mut uids: Vec<u32> = session
        .uid_search(build_search_query(&search_filter))
        .map_err(|e| imap_err("SEARCH", e))?
        .into_iter()
        .collect();
    // Newest first ≈ highest UID first (UIDs ascend with arrival
    // within one UIDVALIDITY generation); the route re-sorts the
    // merged list by date anyway.
    uids.sort_unstable_by(|a, b| b.cmp(a));
    if uids.len() > LINKED_SEARCH_UID_CAP {
        // D5: fail BEFORE skip/take so a 60k hit never becomes a
        // silent first page of 25.
        return Err(ListError::Usage(format!(
            "IMAP SEARCH matched {} (cap {LINKED_SEARCH_UID_CAP}) — narrow --since/--before",
            uids.len()
        )));
    }
    let uids: Vec<u32> = uids.into_iter().skip(filter.offset).take(limit).collect();
    if uids.is_empty() {
        return Ok((Vec::new(), note));
    }
    let set = uids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    fetch_summaries(session, cache_key, &target, uidvalidity, &set, true).map(|v| (label(v), note))
}

fn fetch_summaries(
    session: &mut ImapSession,
    cache_key: &str,
    target: &str,
    uidvalidity: u32,
    set: &str,
    uid: bool,
) -> Result<Vec<EmailSummary>, ListError> {
    let fetches = if uid {
        session.uid_fetch(set, LIST_FETCH_QUERY)
    } else {
        session.fetch(set, LIST_FETCH_QUERY)
    }
    .map_err(|e| imap_err("FETCH", e))?;
    let fetch_count = fetches.len();
    let mut out: Vec<EmailSummary> = fetches
        .iter()
        .filter_map(|f| summary_from_fetch(uidvalidity, f))
        .collect();
    // #38: FETCH rows landed but zero headers parsed → engine fault,
    // not "empty inbox" (agents must not treat as success).
    if out.is_empty() && fetch_count > 0 {
        return Err(ListError::Engine(format!(
            "IMAP FETCH returned {fetch_count} message(s) but none could be summarized \
             (missing/unparseable headers) — retry or re-link this inbox"
        )));
    }
    out.sort_by(|a, b| b.received_at.cmp(&a.received_at));
    remember_validity(cache_key, uidvalidity, target);
    Ok(out)
}

// ── Summary shaping (headers-only fetch → EmailSummary) ─────────────────

/// One summary out of a `UID FETCH (UID FLAGS INTERNALDATE
/// BODY.PEEK[HEADER])` item. Header bytes parse through mail-parser
/// (RFC 2047 display names decode for free). `has_attachment` is the
/// root Content-Type heuristic (multipart/mixed) — headers-only can't
/// know for sure; the full `read` is exact.
fn summary_from_fetch(
    uidvalidity: u32,
    fetch: &imap::types::Fetch<'_>,
) -> Option<EmailSummary> {
    let uid = fetch.uid?;
    let header_bytes = fetch.header()?;
    let msg = MessageParser::default().parse(header_bytes)?;
    let addr = |a: Option<&mail_parser::Address<'_>>| -> Vec<MailAddr> {
        a.map(|a| {
            a.iter()
                .filter_map(|x| {
                    let email = x.address.as_deref()?.trim().to_string();
                    if email.is_empty() {
                        return None;
                    }
                    Some(MailAddr {
                        name: x.name.as_deref().map(str::to_string),
                        email,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
    };
    let received_at = fetch
        .internal_date()
        .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default();
    let root_ct = msg
        .root_part()
        .headers()
        .iter()
        .find(|h| h.name == mail_parser::HeaderName::ContentType)
        .and_then(|h| h.value.as_content_type());
    let has_attachment = root_ct
        .map(|ct| {
            ct.ctype().eq_ignore_ascii_case("multipart")
                && ct
                    .subtype()
                    .map(|s| s.eq_ignore_ascii_case("mixed"))
                    .unwrap_or(false)
        })
        .unwrap_or(false);
    Some(EmailSummary {
        id: external::encode_uid_token(uidvalidity, uid),
        thread_id: None,
        from: addr(msg.from()),
        to: addr(msg.to()),
        subject: msg.subject().unwrap_or_default().to_string(),
        received_at,
        unread: !fetch.flags().iter().any(|f| matches!(f, Flag::Seen)),
        has_attachment,
        folder: None,
    })
}

// ── The mail watcher (W20) ──────────────────────────────────────────────

/// Log in for the mail watcher: the same one auth point as every other read.
pub fn watch_open(inbox: &MailExternalInbox, password: &str) -> Result<ImapSession, String> {
    login_now(inbox, password)
}

/// One poll: `EXAMINE` (read-only, so no flag on any message can change) and a
/// `UID FETCH <last+1>:*` of headers with `BODY.PEEK`. The first poll only
/// sets the cursor; a UIDVALIDITY change resets it (and the notice store's
/// dedupe by Message-ID means nothing is told twice).
pub fn watch_poll(
    session: &mut ImapSession,
    cursor: &mut crate::mail::watch::store::Cursor,
) -> Result<Vec<crate::mail::watch::poll::NewMail>, String> {
    let mailbox = session.examine("INBOX").map_err(|e| imap_err("EXAMINE", e))?;
    let validity = mailbox.uid_validity.unwrap_or(0);
    let uid_next = mailbox.uid_next;
    let exists = mailbox.exists;
    let fresh_generation = cursor.uidvalidity != Some(validity);
    let Some(last) = cursor.last_uid.filter(|_| !fresh_generation) else {
        // Nothing before this moment is news. `uid_next` is the fast path;
        // a server without it answers through the newest message's UID.
        let high = match uid_next {
            Some(n) => n.saturating_sub(1),
            None if exists == 0 => 0,
            None => {
                let fetches = session.fetch(exists.to_string(), "(UID)").map_err(|e| imap_err("FETCH", e))?;
                fetches.iter().filter_map(|f| f.uid).max().unwrap_or(0)
            }
        };
        cursor.uidvalidity = Some(validity);
        cursor.last_uid = Some(high);
        return Ok(Vec::new());
    };
    let fetches = session
        .uid_fetch(format!("{}:*", last + 1), "(UID INTERNALDATE BODY.PEEK[HEADER])")
        .map_err(|e| imap_err("UID FETCH", e))?;
    let mut out = Vec::new();
    let mut high = last;
    for f in fetches.iter() {
        // `n:*` always returns the newest message, even at or below n.
        let Some(uid) = f.uid.filter(|u| *u > last) else { continue };
        high = high.max(uid);
        let Some(header) = f.header() else { continue };
        let Some(msg) = MessageParser::default().parse(header) else { continue };
        let received_at = f.internal_date().map(|d| d.with_timezone(&chrono::Utc).to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
        let from = msg
            .from()
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let email = x.address.as_deref()?.trim().to_string();
                        (!email.is_empty()).then(|| MailAddr { name: x.name.as_deref().map(str::to_string), email })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let auto_submitted = msg
            .header_values(mail_parser::HeaderName::Other("Auto-Submitted".into()))
            .filter_map(|v| v.as_text())
            .any(|v| v.trim().to_ascii_lowercase().starts_with("auto-"));
        let auth_lines = msg
            .header_values(mail_parser::HeaderName::Other("Authentication-Results".into()))
            .filter_map(|v| v.as_text())
            .map(str::to_string)
            .collect();
        out.push(crate::mail::watch::poll::NewMail {
            email_id: external::encode_uid_token(validity, uid),
            rfc_message_id: msg.message_id().unwrap_or_default().to_string(),
            from,
            subject: msg.subject().unwrap_or_default().to_string(),
            received_at: received_at.unwrap_or_else(|| chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
            auth_lines,
            auto_submitted,
        });
    }
    cursor.uidvalidity = Some(validity);
    cursor.last_uid = Some(high);
    Ok(out)
}

// ── The trait impl ──────────────────────────────────────────────────────

impl ImapOps for RealImapOps {
    fn check_connect(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
    ) -> Result<ConnectCheck, String> {
        let mut session = login(inbox, password)?;
        let drafts_folder = resolve_drafts_folder(&mut session, inbox)?;
        let _ = session.logout();
        // A clean IMAP connect + login is inbox-health news: clear any
        // stale `error`/`last_error` so a previously-failed inbox that now
        // authenticates shows `connected`. Best-effort — a status-write
        // failure must never fail the check. (On the ADD path the row is
        // not yet persisted, so this UPDATE is a harmless no-op.)
        external::record_check(&inbox.id, Ok(()));
        Ok(ConnectCheck { drafts_folder })
    }

    fn list_inbox(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        filter: &ListFilter,
        limit: usize,
    ) -> Result<Vec<EmailSummary>, ListError> {
        let mut session = login(inbox, password)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let result = list_on_session(&mut session, &inbox.id, filter, limit, now);
        let _ = session.logout();
        result
    }

    fn list_inbox_scoped(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        filter: &ListFilter,
        limit: usize,
    ) -> Result<(Vec<EmailSummary>, Option<String>), ListError> {
        let mut session = login(inbox, password)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let result = list_on_session_scoped(&mut session, &inbox.id, filter, limit, now);
        let _ = session.logout();
        result
    }

    fn fetch_raw(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        uid_token: &str,
    ) -> Result<Option<RawEmail>, String> {
        if external::parse_uid_token(uid_token).is_none() {
            return Ok(None); // malformed token = unknown message
        };
        let mut session = login(inbox, password)?;
        let result = fetch_raw_on_session(&mut session, uid_token, &inbox.id);
        let _ = session.logout();
        result
    }

    fn mark_seen(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        uid_token: &str,
    ) -> Result<(), String> {
        let mut session = login(inbox, password)?;
        let result = mark_seen_on_session(&mut session, uid_token, &inbox.id);
        let _ = session.logout();
        result
    }

    fn fetch_raw_and_mark_seen(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        uid_token: &str,
    ) -> Result<Option<RawEmail>, String> {
        if external::parse_uid_token(uid_token).is_none() {
            return Ok(None);
        }
        let mut session = login(inbox, password)?;
        let result = fetch_and_mark_on_session(&mut session, uid_token, &inbox.id);
        let _ = session.logout();
        result
    }

    fn append_draft(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        folder: &str,
        rfc822: &[u8],
    ) -> Result<(), String> {
        let mut session = login(inbox, password)?;
        let result = append_draft_to(&mut session, folder, rfc822).map(|_| ());
        let _ = session.logout();
        result
    }

    fn append_draft_uid(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        folder: &str,
        rfc822: &[u8],
    ) -> Result<Option<String>, String> {
        let mut session = login(inbox, password)?;
        let result = append_draft_to(&mut session, folder, rfc822);
        let _ = session.logout();
        result
    }

    fn find_by_message_id(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        folder: &str,
        message_id: &str,
    ) -> Result<Vec<String>, String> {
        let query = message_id_search(message_id)?;
        let mut session = login(inbox, password)?;
        let result = find_by_message_id_on_session(&mut session, folder, &query);
        let _ = session.logout();
        result
    }

    fn manage(
        &self,
        inbox: &MailExternalInbox,
        password: &str,
        op: &ManageOp,
    ) -> Result<ManageOutcome, ListError> {
        let mut session = login(inbox, password).map_err(ListError::Engine)?;
        let result = manage_on_session(&mut session, op);
        let _ = session.logout();
        result
    }
}

// ── ⚠ LIVE-BOX #3: S11 management ops (MOVE / STORE / CREATE / RENAME) ───
//
// DELETE is ALWAYS a MOVE to Trash (never an EXPUNGE) — there is no
// permanent-deletion code path here. Move/archive/delete use RFC 6851
// `UID MOVE`; a server WITHOUT the MOVE extension surfaces the server's
// error verbatim (we deliberately do NOT fall back to COPY + STORE
// \Deleted + EXPUNGE, so K2 can never expunge a message). Archive/Trash
// resolution reuses the `pick_archive_folder`/`pick_trash_folder`
// SPECIAL-USE patterns (same UTF-7 / SPECIAL-USE-variance caveats as
// [`survey_folders`]). Message ops STATUS each LIST name for
// UIDVALIDITY, then SELECT the matching folder (two folders sharing
// validity fail loud). A rebuilt / unmatched mailbox → an honest
// re-list hint, never the wrong message.

/// LIST "" * → the folder NAMES (for Move-Named / rename / list).
fn manage_list_names(session: &mut ImapSession) -> Result<Vec<String>, ListError> {
    let names = session.list(Some(""), Some("*")).map_err(|e| ListError::Engine(imap_err("LIST", e)))?;
    Ok(names.iter().map(|n: &Name| n.name().to_string()).collect())
}

/// LIST "" * → `(name, has <attr> special-use)` for a chosen SPECIAL-USE
/// attribute (feeds the pure Junk/Archive/Trash pickers).
fn manage_survey_special(
    session: &mut ImapSession,
    matches: impl Fn(&NameAttribute) -> bool,
) -> Result<Vec<(String, bool)>, ListError> {
    let names = session.list(Some(""), Some("*")).map_err(|e| ListError::Engine(imap_err("LIST", e)))?;
    Ok(names
        .iter()
        .map(|n: &Name| {
            let special = n.attributes().iter().any(&matches);
            (n.name().to_string(), special)
        })
        .collect())
}

/// Well-known mailboxes probed (STATUS) before STATUSing every label.
/// Gmail's 50+ user labels make a full walk ~13s; Sent SELECT of a
/// 66k-message folder is another ~12s. Probe these names first so a
/// Sent read does not STATUS every label. Collision among these names
/// still fails loud (INBOX vs All Mail both validity N).
const HINT_MAILBOXES: &[&str] = &[
    "INBOX",
    "[Gmail]/Sent Mail",
    "[Gmail]/Drafts",
    "[Gmail]/Trash",
    "[Gmail]/All Mail",
    "[Gmail]/Spam",
    "Sent",
    "Drafts",
    "Trash",
];

const VALIDITY_CACHE_TTL: Duration = Duration::from_secs(300);

struct CachedValidity {
    at: Instant,
    /// UIDVALIDITY → folder names (len>1 = collision).
    by_validity: HashMap<u32, Vec<String>>,
}

fn validity_cache() -> &'static Mutex<HashMap<String, CachedValidity>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedValidity>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn remember_validity(cache_key: &str, validity: u32, folder: &str) {
    if cache_key.is_empty() {
        return;
    }
    let Ok(mut guard) = validity_cache().lock() else {
        return;
    };
    let entry = guard.entry(cache_key.to_string()).or_insert_with(|| CachedValidity {
        at: Instant::now(),
        by_validity: HashMap::new(),
    });
    entry.at = Instant::now();
    let names = entry.by_validity.entry(validity).or_default();
    if !names.iter().any(|n| n.eq_ignore_ascii_case(folder)) {
        names.push(folder.to_string());
    }
}

fn cached_folders(cache_key: &str, validity: u32) -> Option<Vec<String>> {
    if cache_key.is_empty() {
        return None;
    }
    let Ok(guard) = validity_cache().lock() else {
        return None;
    };
    let entry = guard.get(cache_key)?;
    if entry.at.elapsed() > VALIDITY_CACHE_TTL {
        return None;
    }
    entry.by_validity.get(&validity).cloned()
}

fn invalidate_cache(cache_key: &str) {
    if cache_key.is_empty() {
        return;
    }
    if let Ok(mut guard) = validity_cache().lock() {
        guard.remove(cache_key);
    }
}

#[cfg(test)]
fn clear_validity_cache() {
    if let Ok(mut guard) = validity_cache().lock() {
        guard.clear();
    }
}

fn name_is_noselect(n: &Name) -> bool {
    n.attributes()
        .iter()
        .any(|a| matches!(a, NameAttribute::NoSelect))
}

fn status_validity(session: &mut ImapSession, name: &str) -> Option<u32> {
    session
        .status(name, "(UIDVALIDITY)")
        .ok()
        .map(|m| m.uid_validity.unwrap_or(0))
}

fn select_named(
    session: &mut ImapSession,
    folder: &str,
    want_validity: u32,
    uid: u32,
    cache_key: &str,
) -> Result<(String, u32), String> {
    let mailbox = session.select(folder).map_err(|e| imap_err("SELECT", e))?;
    let got = mailbox.uid_validity.unwrap_or(0);
    if got != want_validity {
        invalidate_cache(cache_key);
        return Err(format!(
            "mailbox '{folder}' UIDVALIDITY is {got}, token wanted {want_validity} — re-list"
        ));
    }
    remember_validity(cache_key, want_validity, folder);
    Ok((folder.to_string(), uid))
}

/// LIST folder names, STATUS (skip `\Noselect`), then SELECT the
/// single matching mailbox and return `(folder, uid)` with it selected.
/// Two folders sharing validity → fail loud (do not first-match).
///
/// `cache_key` is the linked-inbox id. A hit SELECTs the remembered
/// folder and skips the STATUS storm (second `k2 mail read` in a
/// session). Miss: STATUS well-known names that appear in LIST
/// first; only then STATUS every remaining label.
fn select_folder_for_uid(
    session: &mut ImapSession,
    uid_token: &str,
    cache_key: &str,
) -> Result<(String, u32), String> {
    let Some((want_validity, uid)) = external::parse_uid_token(uid_token) else {
        return Err(format!("malformed message token '{uid_token}'"));
    };

    if let Some(names) = cached_folders(cache_key, want_validity) {
        match names.len() {
            0 => {}
            1 => match select_named(session, &names[0], want_validity, uid, cache_key) {
                Ok(hit) => return Ok(hit),
                Err(_) => invalidate_cache(cache_key),
            },
            _ => {
                return Err(external::colliding_uidvalidity_hint(want_validity, &names))
            }
        }
    }

    let listed = session
        .list(Some(""), Some("*"))
        .map_err(|e| imap_err("LIST", e))?;
    let selectable: Vec<String> = listed
        .iter()
        .filter(|n| !name_is_noselect(n))
        .map(|n| n.name().to_string())
        .collect();

    let mut matches: Vec<String> = Vec::new();
    let mut remaining: Vec<String> = Vec::new();
    for name in &selectable {
        if HINT_MAILBOXES
            .iter()
            .any(|h| name.eq_ignore_ascii_case(h))
        {
            match status_validity(session, name) {
                Some(v) => {
                    remember_validity(cache_key, v, name);
                    if v == want_validity {
                        matches.push(name.clone());
                    }
                }
                None => continue,
            }
        } else {
            remaining.push(name.clone());
        }
    }
    match matches.len() {
        2.. => {
            return Err(external::colliding_uidvalidity_hint(want_validity, &matches))
        }
        1 => {
            return select_named(session, &matches[0], want_validity, uid, cache_key)
        }
        0 => {}
    }

    for name in remaining {
        match status_validity(session, &name) {
            Some(v) => {
                remember_validity(cache_key, v, &name);
                if v == want_validity {
                    matches.push(name);
                }
            }
            // \Noselect / no permission — skip. The crate surfaces a
            // generic Err, so a whole-session death is indistinguishable
            // from a per-folder placeholder (Gmail `[Gmail]`).
            None => continue,
        }
    }
    match matches.len() {
        0 => Err(external::unmatched_uidvalidity_hint(want_validity)),
        1 => select_named(session, &matches[0], want_validity, uid, cache_key),
        _ => Err(external::colliding_uidvalidity_hint(want_validity, &matches)),
    }
}

/// SELECT by token UIDVALIDITY, return the UID. A malformed token,
/// unmatched validity, or a colliding validity is a loud error — never
/// a MOVE of the WRONG message. (Name kept: callers + PRD D2.)
fn select_inbox_for_uid(session: &mut ImapSession, uid_token: &str) -> Result<u32, ListError> {
    select_folder_for_uid(session, uid_token, "")
        .map(|(_, uid)| uid)
        .map_err(ListError::Engine)
}

fn fetch_body_on_selected(
    session: &mut ImapSession,
    uid: u32,
) -> Result<Option<RawEmail>, String> {
    let fetches = session
        .uid_fetch(uid.to_string(), "(UID FLAGS INTERNALDATE BODY.PEEK[])")
        .map_err(|e| imap_err("FETCH", e))?;
    Ok(fetches.iter().find(|f| f.uid == Some(uid)).and_then(|f| {
        Some(RawEmail {
            received_at_iso: f
                .internal_date()
                .map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
                .unwrap_or_default(),
            unread: !f.flags().iter().any(|fl| matches!(fl, Flag::Seen)),
            raw: f.body()?.to_vec(),
        })
    }))
}

fn fetch_raw_on_session(
    session: &mut ImapSession,
    uid_token: &str,
    cache_key: &str,
) -> Result<Option<RawEmail>, String> {
    if external::parse_uid_token(uid_token).is_none() {
        return Ok(None); // malformed token = unknown message
    }
    let (_, uid) = select_folder_for_uid(session, uid_token, cache_key)?;
    fetch_body_on_selected(session, uid)
}

fn mark_seen_on_session(
    session: &mut ImapSession,
    uid_token: &str,
    cache_key: &str,
) -> Result<(), String> {
    let (_, uid) = select_folder_for_uid(session, uid_token, cache_key)?;
    session
        .uid_store(uid.to_string(), "+FLAGS (\\Seen)")
        .map_err(|e| imap_err("STORE", e))?;
    Ok(())
}

fn fetch_and_mark_on_session(
    session: &mut ImapSession,
    uid_token: &str,
    cache_key: &str,
) -> Result<Option<RawEmail>, String> {
    if external::parse_uid_token(uid_token).is_none() {
        return Ok(None);
    }
    let (_, uid) = select_folder_for_uid(session, uid_token, cache_key)?;
    let raw = fetch_body_on_selected(session, uid)?;
    if raw.is_some() {
        session
            .uid_store(uid.to_string(), "+FLAGS (\\Seen)")
            .map_err(|e| imap_err("STORE", e))?;
    }
    Ok(raw)
}

/// UID STORE +/-FLAGS for one flag (`\Seen` / `\Flagged`).
fn store_flag(session: &mut ImapSession, uid: u32, flag: &str, on: bool) -> Result<(), ListError> {
    let op = if on { "+FLAGS" } else { "-FLAGS" };
    session
        .uid_store(uid.to_string(), format!("{op} ({flag})"))
        .map(|_| ())
        .map_err(|e| ListError::Engine(imap_err("STORE", e)))
}

/// Resolve a Move destination folder name (Inbox/Junk/Named) against the
/// live LIST. A mistyped Named/Junk is [`ListError::UnknownFolder`].
fn resolve_move_dest(session: &mut ImapSession, dest: &MailFolder) -> Result<String, ListError> {
    match dest {
        MailFolder::All => Err(ListError::Usage("a message moves to one folder, not every folder".to_string())),
        MailFolder::Inbox => Ok("INBOX".to_string()),
        MailFolder::Junk => {
            let folders = manage_survey_special(session, |a| matches!(a, NameAttribute::Junk))?;
            external::pick_junk_folder(&folders).ok_or_else(|| ListError::UnknownFolder {
                requested: "junk".to_string(),
                available: folders.into_iter().map(|(n, _)| n).collect(),
            })
        }
        MailFolder::Named(want) => {
            let names = manage_list_names(session)?;
            names
                .iter()
                .find(|n| n.eq_ignore_ascii_case(want))
                .cloned()
                .ok_or_else(|| ListError::UnknownFolder { requested: want.clone(), available: names })
        }
    }
}

/// Decide the mailbox name to hand to CREATE so a BARE name lands in the
/// server's PERSONAL namespace. Dovecot-style servers root user folders
/// under `INBOX<delim>` (e.g. `INBOX.Work`) and reject a bare `Work`;
/// Gmail (`[Gmail]/…`) and root-namespace servers take it as-is. We only
/// prepend `INBOX<delim>` when the LISTed hierarchy actually shows an
/// INBOX-rooted namespace AND the caller has not already supplied a path.
/// Pure (no I/O) so it is unit-testable off the LIST result alone.
fn namespaced_folder_name(names: &[String], delimiter: Option<&str>, want: &str) -> String {
    let Some(delim) = delimiter.filter(|d| !d.is_empty()) else {
        return want.to_string();
    };
    // Caller already gave a hierarchy path (nested or prefixed) — respect it.
    if want.contains(delim) {
        return want.to_string();
    }
    let prefix = format!("INBOX{delim}");
    // INBOX-rooted server: at least one existing folder lives under it.
    let inbox_rooted = names.iter().any(|n| n.starts_with(&prefix));
    if inbox_rooted {
        format!("{prefix}{want}")
    } else {
        want.to_string()
    }
}

/// Extract a namespace prefix a server SUGGESTS in a CREATE error, e.g.
/// `… nonexistent namespace (Mailbox name should probably be prefixed
/// with: INBOX.)` → `INBOX.`. `None` when the error carries no such hint.
fn suggested_create_prefix(err: &str) -> Option<String> {
    let lower = err.to_ascii_lowercase();
    let at = lower.find("prefixed with:")?;
    let tail = err[at + "prefixed with:".len()..].trim_start();
    let prefix: String = tail
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != ')' && *c != '"' && *c != '\'')
        .collect();
    if prefix.is_empty() {
        None
    } else {
        Some(prefix)
    }
}

/// The single management dispatch on an open session.
fn manage_on_session(session: &mut ImapSession, op: &ManageOp) -> Result<ManageOutcome, ListError> {
    match op {
        ManageOp::FolderList => Ok(ManageOutcome {
            folders: manage_list_names(session)?,
            ..Default::default()
        }),
        ManageOp::FolderCreate { name } => {
            // Derive the server's hierarchy from LIST so a BARE folder name
            // lands in the personal namespace. Dovecot-style servers root
            // user folders at `INBOX.<x>` and reject a bare `Work` with a
            // "nonexistent namespace" error; Gmail (`[Gmail]/…`) and
            // root-namespace servers take the bare name. Detect, don't assume.
            let listed = session
                .list(Some(""), Some("*"))
                .map_err(|e| ListError::Engine(imap_err("LIST", e)))?;
            let delimiter = listed.iter().find_map(|n| n.delimiter()).map(str::to_string);
            let folder_names: Vec<String> = listed.iter().map(|n| n.name().to_string()).collect();
            let target = namespaced_folder_name(&folder_names, delimiter.as_deref(), name);
            match session.create(&target) {
                Ok(()) => Ok(ManageOutcome::default()),
                Err(e) => {
                    // The server may itself SUGGEST the prefix in its error
                    // ("… prefixed with: INBOX."). Retry ONCE with it — but
                    // only if it differs from what we already tried.
                    let msg = imap_err("CREATE", e);
                    if let Some(prefix) = suggested_create_prefix(&msg) {
                        let retried = format!("{prefix}{name}");
                        if retried != target {
                            session
                                .create(&retried)
                                .map_err(|e2| ListError::Engine(imap_err("CREATE", e2)))?;
                            return Ok(ManageOutcome::default());
                        }
                    }
                    Err(ListError::Engine(msg))
                }
            }
        }
        ManageOp::FolderRename { from, to } => {
            let names = manage_list_names(session)?;
            let real = names.iter().find(|n| n.eq_ignore_ascii_case(from)).cloned().ok_or_else(
                || ListError::UnknownFolder { requested: from.to_string(), available: names.clone() },
            )?;
            session
                .rename(&real, to)
                .map_err(|e| ListError::Engine(imap_err("RENAME", e)))?;
            Ok(ManageOutcome::default())
        }
        ManageOp::Flags { uid_token, read, flagged } => {
            let uid = select_inbox_for_uid(session, uid_token)?;
            if let Some(r) = read {
                store_flag(session, uid, "\\Seen", *r)?;
            }
            if let Some(f) = flagged {
                store_flag(session, uid, "\\Flagged", *f)?;
            }
            Ok(ManageOutcome::default())
        }
        ManageOp::Move { uid_token, dest } => {
            let folder = resolve_move_dest(session, dest)?;
            let uid = select_inbox_for_uid(session, uid_token)?;
            session
                .uid_mv(uid.to_string(), &folder)
                .map_err(|e| ListError::Engine(imap_err("UID MOVE", e)))?;
            Ok(ManageOutcome { folder: Some(folder), ..Default::default() })
        }
        ManageOp::Archive { uid_token } => {
            let folders = manage_survey_special(session, |a| matches!(a, NameAttribute::Archive))?;
            let folder = external::pick_archive_folder(&folders).ok_or_else(|| {
                ListError::UnknownFolder {
                    requested: "archive".to_string(),
                    available: folders.into_iter().map(|(n, _)| n).collect(),
                }
            })?;
            let uid = select_inbox_for_uid(session, uid_token)?;
            session
                .uid_mv(uid.to_string(), &folder)
                .map_err(|e| ListError::Engine(imap_err("UID MOVE", e)))?;
            Ok(ManageOutcome { folder: Some(folder), ..Default::default() })
        }
        ManageOp::Trash { uid_token } => {
            // DELETE = move to Trash. NEVER an EXPUNGE.
            let folders = manage_survey_special(session, |a| matches!(a, NameAttribute::Trash))?;
            let folder = external::pick_trash_folder(&folders).ok_or_else(|| {
                ListError::UnknownFolder {
                    requested: "trash".to_string(),
                    available: folders.into_iter().map(|(n, _)| n).collect(),
                }
            })?;
            let uid = select_inbox_for_uid(session, uid_token)?;
            session
                .uid_mv(uid.to_string(), &folder)
                .map_err(|e| ListError::Engine(imap_err("UID MOVE", e)))?;
            Ok(ManageOutcome { folder: Some(folder), ..Default::default() })
        }
    }
}

/// APPEND with `\Draft` (session-level so the loopback mock exercises
/// the exact production conversation).
/// APPEND with `\Draft`; the `uid:<validity>:<uid>` token of the new draft
/// when the server answers APPENDUID (RFC 4315 UIDPLUS), else `None`.
fn append_draft_to(session: &mut ImapSession, folder: &str, rfc822: &[u8]) -> Result<Option<String>, String> {
    let appended = session
        .append(folder, rfc822)
        .flag(Flag::Draft)
        .finish()
        .map_err(|e| imap_err("APPEND", e))?;
    let uid = appended.uids.as_ref().and_then(|u| u.first()).and_then(|m| match m {
        imap_proto::UidSetMember::Uid(u) => Some(*u),
        imap_proto::UidSetMember::UidRange(r) => Some(*r.start()),
    });
    Ok(match (appended.uid_validity, uid) {
        (Some(v), Some(u)) => Some(external::encode_uid_token(v, u)),
        _ => None,
    })
}

/// `HEADER Message-ID "<id>"` for a Message-ID K2 stamped: refused when it
/// holds anything that could leave the quoted string (a quote, a
/// backslash, a space or a control character).
fn message_id_search(message_id: &str) -> Result<String, String> {
    let ok = !message_id.is_empty() && message_id.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\');
    if !ok {
        return Err("a draft's Message-ID can't be searched for".to_string());
    }
    Ok(format!("HEADER Message-ID \"{message_id}\""))
}

/// SELECT `folder`, `UID SEARCH` `query`: the matches as uid tokens, in
/// uid order (feedback 02acfcbc: a draft found again by its Message-ID).
fn find_by_message_id_on_session(session: &mut ImapSession, folder: &str, query: &str) -> Result<Vec<String>, String> {
    let mailbox = session.select(folder).map_err(|e| imap_err("SELECT", e))?;
    let validity = mailbox.uid_validity.unwrap_or(0);
    let mut uids: Vec<u32> = session.uid_search(query).map_err(|e| imap_err("UID SEARCH", e))?.into_iter().collect();
    uids.sort_unstable();
    Ok(uids.into_iter().map(|u| external::encode_uid_token(validity, u)).collect())
}

// ──────────────────────────────────────────────────────────────────────
// Inline unit tests — pure builders + a SCRIPTED LOOPBACK MOCK for the
// connect/LIST/APPEND conversation (127.0.0.1 ephemeral port, no real
// network, no TLS — the production path's TLS is rustls-with-
// verification and is deliberately not mockable).
// ──────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    // ── pure builders ──

    #[test]
    fn search_query_covers_the_listfilter_surface_and_escapes() {
        assert_eq!(build_search_query(&ListFilter::default()), "ALL");
        let f = ListFilter {
            unread_only: true,
            query: Some("verify \"now\"".to_string()),
            from: Some("git\\hub".to_string()),
            since_unix: Some(1_783_000_000), // 2026-07-02
            ..Default::default()
        };
        let q = build_search_query(&f);
        assert!(q.starts_with("UNSEEN SINCE "), "{q}");
        assert!(q.contains("-2026 FROM \"git\\\\hub\""), "{q}");
        assert!(q.contains("OR SUBJECT \"verify \\\"now\\\"\" BODY \"verify \\\"now\\\"\""), "{q}");
        // CR/LF can never smuggle a second command.
        let f = ListFilter { from: Some("a\r\nA2 DELETE INBOX".to_string()), ..Default::default() };
        let q = build_search_query(&f);
        assert!(!q.contains('\r') && !q.contains('\n'), "{q}");
    }

    #[test]
    fn imap_date_is_english_and_unpadded() {
        // 2026-07-08 12:00 UTC.
        assert_eq!(imap_date(1_783_512_000), "8-Jul-2026");
    }

    #[test]
    fn search_query_emits_since_and_before_date_window() {
        let f = ListFilter {
            after_unix: Some(1_783_512_000),  // 2026-07-08
            before_unix: Some(1_783_598_400), // 2026-07-09
            ..Default::default()
        };
        let q = build_search_query(&f);
        assert!(q.contains("SINCE 8-Jul-2026"), "{q}");
        assert!(q.contains("BEFORE 9-Jul-2026"), "{q}");
        // The wait grace and --since window collapse to the later SINCE.
        let f = ListFilter { since_unix: Some(1), after_unix: Some(1_783_512_000), ..Default::default() };
        let q = build_search_query(&f);
        assert!(q.contains("SINCE 8-Jul-2026") && !q.contains("SINCE 1-Jan-1970"), "{q}");
    }

    #[test]
    fn sequence_page_newest_first_clamps_and_empties() {
        // exists=60000 offset=2000 limit=1 → FETCH 58000 (not UID 58000).
        assert_eq!(
            linked_imap_sequence_page(60_000, 2000, 1),
            Some((58_000, 58_000))
        );
        assert_eq!(
            linked_imap_sequence_page(60_000, 0, 25),
            Some((59_976, 60_000))
        );
        assert_eq!(linked_imap_sequence_page(10, 0, 25), Some((1, 10)));
        assert_eq!(
            linked_imap_sequence_page(5, 5, 1),
            None,
            "offset>=exists is empty"
        );
        assert_eq!(
            linked_imap_sequence_page(0, 0, 25),
            None,
            "exists==0 is empty"
        );
        assert_eq!(linked_imap_sequence_page(10, 8, 25), Some((1, 2)));
    }

    #[test]
    fn linked_window_from_no_dates_injects_since_omits_before() {
        let now = 1_800_000_000;
        let f = ListFilter {
            from: Some("alice@example.com".to_string()),
            ..Default::default()
        };
        let w = linked_list_search_window(&f, now)
            .expect("window ok")
            .expect("window applied");
        assert_eq!(w.after_unix, now - LINKED_LIST_WINDOW_SECS);
        assert_eq!(w.before_unix, None, "BEFORE today would exclude today");
        assert!(w.injected, "injected SINCE, caller passed no dates");
        let q = {
            let mut sf = f.clone();
            sf.after_unix = Some(w.after_unix);
            sf.before_unix = w.before_unix;
            build_search_query(&sf)
        };
        assert!(q.contains("SINCE "), "SINCE not ALL: {q}");
        assert!(!q.contains("ALL"), "must not SEARCH ALL: {q}");
        assert!(!q.contains("BEFORE "), "no IMAP BEFORE: {q}");
        let json = w.to_json();
        assert_eq!(json["injected"], true);
        let hint = json["hint"].as_str().expect("hint");
        let since_ymd = unix_ymd(now - LINKED_LIST_WINDOW_SECS);
        assert!(
            hint.contains("searched last 30 days"),
            "inject hint: {hint}"
        );
        assert!(hint.contains(&since_ymd), "actual since date: {hint}");
        assert!(hint.contains("through now"), "hint: {hint}");
        assert!(
            hint.contains("pass --since/--before to move the window"),
            "hint: {hint}"
        );
        // D4: CLI prints this hint on hit AND miss — JSON carries it either way.
        assert!(!hint.is_empty());
    }

    #[test]
    fn linked_window_since_2017_no_before_is_usage() {
        let after =
            crate::mail::messages::parse_date_bound("2017-03-01", 0).expect("2017-03-01 parses");
        let now =
            crate::mail::messages::parse_date_bound("2026-08-25", 0).expect("2026-08-25 parses");
        let f = ListFilter {
            after_unix: Some(after),
            ..Default::default()
        };
        match linked_list_search_window(&f, now) {
            Err(ListError::Usage(hint)) => {
                assert!(hint.contains("2017-03-01"), "{hint}");
                assert!(hint.contains("through now"), "{hint}");
                assert!(hint.contains("pass --before"), "{hint}");
                assert!(hint.contains("within 30 days"), "{hint}");
                assert!(
                    hint.contains("--since 2017-03-01 --before 2017-04-01"),
                    "{hint}"
                );
            }
            other => panic!("expected Usage 400, got {other:?}"),
        }
    }

    #[test]
    fn linked_window_since_7d_no_before_omits_imap_before() {
        let now =
            crate::mail::messages::parse_date_bound("2026-08-25", 0).expect("2026-08-25 parses");
        let after = crate::mail::messages::parse_date_bound("7d", now).expect("7d parses");
        let f = ListFilter {
            after_unix: Some(after),
            ..Default::default()
        };
        let w = linked_list_search_window(&f, now)
            .expect("window ok")
            .expect("window applied");
        assert_eq!(w.after_unix, after);
        assert_eq!(w.before_unix, None, "omit IMAP BEFORE (through now)");
        assert!(!w.injected);
        let q = {
            let mut sf = f.clone();
            sf.after_unix = Some(w.after_unix);
            sf.before_unix = w.before_unix;
            build_search_query(&sf)
        };
        assert!(q.contains(&format!("SINCE {}", imap_date(after))), "{q}");
        assert!(!q.contains("BEFORE "), "no IMAP BEFORE: {q}");
        let hint = w.to_json()["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains(&unix_ymd(after)), "actual since: {hint}");
        assert!(hint.contains("through now"), "{hint}");
    }

    /// `--since 30d` is always in the window: at every hour of the day,
    /// and when the IMAP session reads the clock again seconds later
    /// (across a second, an hour or midnight). The date 30 days ago is in
    /// at every hour too; 31 days (or `31d`) is out (feedback 112a5264).
    #[test]
    fn linked_window_since_30d_is_in_at_every_hour() {
        let midnight =
            crate::mail::messages::parse_date_bound("2026-11-30", 0).expect("2026-11-30 parses");
        let day30 = crate::mail::messages::parse_date_bound("2026-10-31", 0).expect("2026-10-31");
        for at in [0, 1, 59, 3_599, 3_600, 43_200, 82_800, 86_399] {
            let route_now = midnight + at;
            let after = crate::mail::messages::parse_date_bound("30d", route_now).expect("30d");
            for dt in [0, 1, 5, 59, 599] {
                let f = ListFilter { after_unix: Some(after), ..Default::default() };
                let w = linked_list_search_window(&f, route_now + dt)
                    .unwrap_or_else(|e| panic!("30d at +{at}s, read again +{dt}s: refused: {e:?}"))
                    .expect("window applied");
                assert_eq!(w.after_unix, after, "30d at +{at}s +{dt}s");
            }
            let f = ListFilter { after_unix: Some(day30), ..Default::default() };
            assert!(
                linked_list_search_window(&f, route_now).is_ok(),
                "--since 2026-10-31 on 2026-11-30 at +{at}s is 30 days back: refused"
            );
            for out in ["31d", "2026-10-30"] {
                let a = crate::mail::messages::parse_date_bound(out, route_now).expect(out);
                let f = ListFilter { after_unix: Some(a), ..Default::default() };
                match linked_list_search_window(&f, route_now) {
                    Err(ListError::Usage(hint)) => assert!(hint.contains("within 30 days"), "{hint}"),
                    other => panic!("--since {out} at +{at}s: want Usage, got {other:?}"),
                }
            }
        }
    }

    #[test]
    fn linked_window_since_and_before_one_month_is_ok() {
        let after =
            crate::mail::messages::parse_date_bound("2017-03-01", 0).expect("2017-03-01");
        let before =
            crate::mail::messages::parse_date_bound("2017-03-31", 0).expect("2017-03-31");
        let now =
            crate::mail::messages::parse_date_bound("2026-08-25", 0).expect("2026-08-25");
        let f = ListFilter {
            after_unix: Some(after),
            before_unix: Some(before),
            ..Default::default()
        };
        let w = linked_list_search_window(&f, now)
            .expect("window ok")
            .expect("window applied");
        assert_eq!(w.after_unix, after);
        assert_eq!(w.before_unix, Some(before));
        assert!(!w.injected);
        let q = {
            let mut sf = f.clone();
            sf.after_unix = Some(w.after_unix);
            sf.before_unix = w.before_unix;
            build_search_query(&sf)
        };
        assert!(q.contains("SINCE 1-Mar-2017"), "{q}");
        assert!(q.contains("BEFORE 31-Mar-2017"), "{q}");
        let hint = w.to_json()["hint"].as_str().expect("hint").to_string();
        assert!(hint.contains("2017-03-01"), "{hint}");
        assert!(hint.contains("2017-03-31"), "{hint}");
    }

    #[test]
    fn linked_window_span_over_30d_is_usage() {
        let f = ListFilter {
            after_unix: Some(0),
            before_unix: Some(LINKED_LIST_WINDOW_SECS + 1),
            ..Default::default()
        };
        match linked_list_search_window(&f, 1_800_000_000) {
            Err(ListError::Usage(hint)) => {
                assert!(hint.contains("30 days"), "{hint}");
                assert!(hint.contains(&unix_ymd(0)), "{hint}");
                assert!(hint.contains(&unix_ymd(LINKED_LIST_WINDOW_SECS + 1)), "{hint}");
            }
            other => panic!("expected Usage, got {other:?}"),
        }
    }

    #[test]
    fn linked_window_skipped_when_since_unix_set() {
        let f = ListFilter {
            from: Some("codes@example.com".to_string()),
            since_unix: Some(1_700_000_000),
            ..Default::default()
        };
        match linked_list_search_window(&f, 1_800_000_000) {
            Ok(None) => {}
            other => panic!("D3 must skip when since_unix is set: {other:?}"),
        }
        let q = build_search_query(&f);
        assert!(q.contains("SINCE "), "{q}");
        assert!(
            !q.contains(&imap_date(1_800_000_000 - LINKED_LIST_WINDOW_SECS)),
            "{q}"
        );
    }

    #[test]
    fn mail_help_says_linked_inboxes_are_live_imap_not_a_local_store() {
        let cli = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../cli/k2"));
        assert!(cli.contains("live IMAP"), "k2 mail help must say live IMAP");
        assert!(
            cli.contains("not a local store"),
            "k2 mail help must say not a local store"
        );
        assert!(
            cli.contains("≤30-day window") || cli.contains("30-day search window"),
            "k2 mail help must mention the ≤30-day search window"
        );
        assert!(
            cli.contains("on/after"),
            "k2 mail help must keep --since as on/after"
        );
        assert!(
            cli.contains("requires --before within 30 days of --since"),
            "k2 mail help must say linked IMAP needs --before within 30d of --since"
        );
        let help_mail = cli.split("cmd_help_mail()").nth(1).expect("cmd_help_mail");
        let first = help_mail
            .split("cat <<'EOF'")
            .nth(1)
            .expect("heredoc")
            .lines()
            .find(|l| !l.trim().is_empty())
            .expect("first sentence");
        assert!(
            first.contains("live IMAP"),
            "k2 mail --help first sentence: {first}"
        );
        assert!(first.contains("not a local store"), "{first}");
        let help_msgs = cli
            .split("cmd_help_mail_messages()")
            .nth(1)
            .expect("cmd_help_mail_messages");
        let first = help_msgs
            .split("cat <<'EOF'")
            .nth(1)
            .expect("heredoc")
            .lines()
            .find(|l| !l.trim().is_empty())
            .expect("first sentence");
        assert!(
            first.contains("live IMAP"),
            "k2 mail messages help first sentence: {first}"
        );
        assert!(first.contains("not a local store"), "{first}");
    }

    // ── the scripted loopback mock ──

    /// A minimal scripted IMAP server: greets, then answers each
    /// tagged command by verb. Panics (test failure) on anything
    /// unexpected — the script IS the assertion.
    fn spawn_mock(expect_append_body: Vec<u8>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut seen: Vec<String> = Vec::new();
            w.write_all(b"* OK mock IMAP4rev1 ready\r\n").unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let tag = line.split_whitespace().next().unwrap_or("*").to_string();
                let verb = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_ascii_uppercase();
                match verb.as_str() {
                    "LOGIN" => {
                        // Never OK a wrong password — the mock knows one.
                        if line.contains("\"app-password\"") {
                            w.write_all(format!("{tag} OK LOGIN done\r\n").as_bytes()).unwrap();
                        } else {
                            w.write_all(
                                format!("{tag} NO [AUTHENTICATIONFAILED] bad credentials\r\n")
                                    .as_bytes(),
                            )
                            .unwrap();
                        }
                    }
                    "LIST" => {
                        w.write_all(
                            b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                              * LIST (\\HasNoChildren \\Drafts) \"/\" \"Entwuerfe\"\r\n",
                        )
                        .unwrap();
                        w.write_all(format!("{tag} OK LIST done\r\n").as_bytes()).unwrap();
                    }
                    "APPEND" => {
                        // `... APPEND "folder" (\Draft) {N}` → go-ahead,
                        // read exactly N bytes + CRLF, then OK.
                        assert!(line.contains("(\\Draft)"), "draft flag required: {line}");
                        assert!(line.contains("\"Entwuerfe\""), "wrong folder: {line}");
                        let n: usize = line
                            .rsplit('{')
                            .next()
                            .and_then(|s| s.strip_suffix('}'))
                            .and_then(|s| s.parse().ok())
                            .expect("literal size");
                        w.write_all(b"+ go ahead\r\n").unwrap();
                        let mut buf = vec![0u8; n + 2];
                        reader.read_exact(&mut buf).expect("literal bytes");
                        assert_eq!(&buf[..n], expect_append_body.as_slice(), "APPEND literal");
                        assert_eq!(&buf[n..], b"\r\n");
                        w.write_all(format!("{tag} OK APPEND completed\r\n").as_bytes()).unwrap();
                    }
                    "LOGOUT" => {
                        w.write_all(b"* BYE mock done\r\n").unwrap();
                        w.write_all(format!("{tag} OK LOGOUT done\r\n").as_bytes()).unwrap();
                        break;
                    }
                    other => panic!("mock got unexpected command '{other}': {line}"),
                }
            }
            seen
        });
        (port, handle)
    }

    fn plaintext_session(port: u16, password: &str) -> Result<ImapSession, String> {
        let client = connect_plaintext_for_test("127.0.0.1", port)?;
        client
            .login("rosita@example.com", password)
            .map_err(|(e, _)| imap_err("login", e))
    }

    /// The connect → LOGIN → LIST(SPECIAL-USE) → APPEND-\Draft →
    /// LOGOUT conversation against the scripted mock: the exact
    /// production helpers, minus TLS.
    #[test]
    fn loopback_mock_login_list_detect_and_append_draft() {
        let draft = b"Subject: Re: hi\r\n\r\ndGVzdA==\r\n".to_vec();
        let (port, handle) = spawn_mock(draft.clone());

        let mut session = plaintext_session(port, "app-password").expect("login");
        // Folder survey sees the SPECIAL-USE \Drafts attribute.
        let folders = survey_folders(&mut session).expect("LIST");
        assert_eq!(
            folders,
            vec![("INBOX".to_string(), false), ("Entwuerfe".to_string(), true)]
        );
        assert_eq!(
            external::pick_drafts_folder(&folders).as_deref(),
            Some("Entwuerfe"),
            "SPECIAL-USE wins over name matching"
        );
        // APPEND with \Draft — the mock asserts flag + folder + bytes.
        append_draft_to(&mut session, "Entwuerfe", &draft).expect("APPEND");
        session.logout().expect("LOGOUT");

        let seen = handle.join().expect("mock thread");
        assert!(seen.iter().any(|l| l.contains("LOGIN")), "{seen:?}");
        // The password never appears anywhere BUT the LOGIN line (no
        // logging surface in this test, but the invariant is cheap to
        // pin: nothing else echoes it).
        assert_eq!(
            seen.iter().filter(|l| l.contains("app-password")).count(),
            1,
            "{seen:?}"
        );
    }

    // ── folder-create namespace prefix (#31.3) ──

    #[test]
    fn namespaced_folder_name_prefixes_only_inbox_rooted_servers() {
        // Dovecot: user folders live under `INBOX.` → prefix a bare name.
        let dovecot = vec!["INBOX".to_string(), "INBOX.Archive".to_string()];
        assert_eq!(
            namespaced_folder_name(&dovecot, Some("."), "Work"),
            "INBOX.Work"
        );
        // …but respect a path the caller already prefixed / nested.
        assert_eq!(
            namespaced_folder_name(&dovecot, Some("."), "INBOX.Work"),
            "INBOX.Work"
        );
        // Gmail: `[Gmail]/…`, delimiter '/', NOT INBOX-rooted → leave bare.
        let gmail = vec![
            "INBOX".to_string(),
            "[Gmail]/Sent Mail".to_string(),
            "[Gmail]/Trash".to_string(),
        ];
        assert_eq!(namespaced_folder_name(&gmail, Some("/"), "Work"), "Work");
        // Root-namespace server (flat, no INBOX.-rooted siblings) → bare.
        let flat = vec!["INBOX".to_string(), "Archive".to_string()];
        assert_eq!(namespaced_folder_name(&flat, Some("."), "Work"), "Work");
        // No delimiter reported → never guess.
        assert_eq!(namespaced_folder_name(&dovecot, None, "Work"), "Work");
    }

    #[test]
    fn suggested_create_prefix_reads_the_servers_hint() {
        let err = "CREATE failed: Client tried to access nonexistent namespace. \
                   (Mailbox name should probably be prefixed with: INBOX.)";
        assert_eq!(suggested_create_prefix(err).as_deref(), Some("INBOX."));
        // No hint → nothing to retry with.
        assert_eq!(suggested_create_prefix("CREATE failed: over quota"), None);
    }

    /// A scripted mock for folder-create: greets, LOGIN, answers LIST with
    /// a fixed body, and either accepts CREATE or rejects a BARE name once
    /// (with the server's namespace hint) so the retry path is exercised.
    fn spawn_folder_mock(
        list_body: &'static [u8],
        reject: Option<(&'static str, &'static str)>,
    ) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut seen: Vec<String> = Vec::new();
            w.write_all(b"* OK mock IMAP4rev1 ready\r\n").unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let tag = line.split_whitespace().next().unwrap_or("*").to_string();
                let verb = line.split_whitespace().nth(1).unwrap_or("").to_ascii_uppercase();
                match verb.as_str() {
                    "LOGIN" => {
                        w.write_all(format!("{tag} OK LOGIN done\r\n").as_bytes()).unwrap();
                    }
                    "LIST" => {
                        w.write_all(list_body).unwrap();
                        w.write_all(format!("{tag} OK LIST done\r\n").as_bytes()).unwrap();
                    }
                    "CREATE" => {
                        let bare_fails = reject
                            .map(|(bad, _)| line.contains(bad) && !line.contains("INBOX."))
                            .unwrap_or(false);
                        if bare_fails {
                            let hint = reject.unwrap().1;
                            w.write_all(format!("{tag} NO {hint}\r\n").as_bytes()).unwrap();
                        } else {
                            w.write_all(format!("{tag} OK CREATE done\r\n").as_bytes()).unwrap();
                        }
                    }
                    "LOGOUT" => {
                        w.write_all(b"* BYE mock done\r\n").unwrap();
                        w.write_all(format!("{tag} OK LOGOUT done\r\n").as_bytes()).unwrap();
                        break;
                    }
                    other => panic!("mock got unexpected command '{other}': {line}"),
                }
            }
            seen
        });
        (port, handle)
    }

    /// Dovecot-style: LIST shows `INBOX.` children → a bare `Work` is
    /// auto-prefixed to `INBOX.Work` before CREATE (no error round-trip).
    #[test]
    fn folder_create_auto_prefixes_from_inbox_rooted_list() {
        let (port, handle) = spawn_folder_mock(
            b"* LIST (\\HasNoChildren) \".\" \"INBOX\"\r\n\
              * LIST (\\HasNoChildren) \".\" \"INBOX.Archive\"\r\n",
            None,
        );
        let mut session = plaintext_session(port, "app-password").expect("login");
        manage_on_session(&mut session, &ManageOp::FolderCreate { name: "Work" }).expect("create");
        session.logout().ok();
        let seen = handle.join().expect("mock thread");
        let create = seen.iter().find(|l| l.contains("CREATE")).expect("a CREATE was sent");
        assert!(create.contains("INBOX.Work"), "auto-prefixed: {create}");
    }

    /// Empty account (LIST reveals only INBOX, so auto-detect can't fire):
    /// the bare CREATE is rejected with the server's hint, and we RETRY
    /// with the suggested `INBOX.` prefix.
    #[test]
    fn folder_create_retries_on_server_namespace_hint() {
        let (port, handle) = spawn_folder_mock(
            b"* LIST (\\HasNoChildren) \".\" \"INBOX\"\r\n",
            Some((
                "Work",
                "[CANNOT] Client tried to access nonexistent namespace. \
                 (Mailbox name should probably be prefixed with: INBOX.)",
            )),
        );
        let mut session = plaintext_session(port, "app-password").expect("login");
        manage_on_session(&mut session, &ManageOp::FolderCreate { name: "Work" }).expect("create");
        session.logout().ok();
        let seen = handle.join().expect("mock thread");
        let creates: Vec<&String> = seen.iter().filter(|l| l.contains("CREATE")).collect();
        assert_eq!(creates.len(), 2, "bare then prefixed: {creates:?}");
        assert!(creates[0].contains("Work") && !creates[0].contains("INBOX."), "{:?}", creates[0]);
        assert!(creates[1].contains("INBOX.Work"), "retry prefixed: {:?}", creates[1]);
    }

    /// Gmail-style (`[Gmail]/…`, '/' delimiter, NOT INBOX-rooted): a bare
    /// name is NOT prefixed — we never blindly prepend `INBOX.`.
    #[test]
    fn folder_create_leaves_gmail_style_names_bare() {
        let (port, handle) = spawn_folder_mock(
            b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
              * LIST (\\HasChildren \\Noselect) \"/\" \"[Gmail]\"\r\n\
              * LIST (\\HasNoChildren \\Sent) \"/\" \"[Gmail]/Sent Mail\"\r\n",
            None,
        );
        let mut session = plaintext_session(port, "app-password").expect("login");
        manage_on_session(&mut session, &ManageOp::FolderCreate { name: "Work" }).expect("create");
        session.logout().ok();
        let seen = handle.join().expect("mock thread");
        let create = seen.iter().find(|l| l.contains("CREATE")).expect("a CREATE was sent");
        assert!(create.contains("Work") && !create.contains("INBOX"), "left bare: {create}");
    }

    /// Wrong credentials fail loudly with the SERVER's text and no
    /// password in the error.
    #[test]
    fn loopback_mock_rejects_bad_credentials() {
        let (port, handle) = spawn_mock(Vec::new());
        let err = plaintext_session(port, "wrong-password").expect_err("must fail");
        assert!(err.contains("AUTHENTICATIONFAILED") || err.contains("bad credentials"), "{err}");
        assert!(!err.contains("wrong-password"), "the password never rides an error: {err}");
        // The client bails before LOGOUT; drop the listener thread.
        drop(handle);
    }

    /// The configured-override branch of drafts resolution: a typo'd
    /// folder is refused WITH the server's real folder list.
    #[test]
    fn loopback_mock_verifies_configured_drafts_folder_exists() {
        let (port, handle) = spawn_mock(Vec::new());
        let mut session = plaintext_session(port, "app-password").expect("login");
        let mut inbox = crate::mail::external::tests::test_inbox(
            "X1",
            "p1",
            "rosita@example.com",
        );
        inbox.drafts_folder = Some("Draftz".to_string());
        let err = resolve_drafts_folder(&mut session, &inbox).expect_err("typo refused");
        assert!(err.contains("'Draftz' does not exist"), "{err}");
        assert!(err.contains("Entwuerfe"), "names the real folders: {err}");
        // And the existing override passes through verbatim.
        inbox.drafts_folder = Some("Entwuerfe".to_string());
        let got = resolve_drafts_folder(&mut session, &inbox).expect("exists");
        assert_eq!(got.as_deref(), Some("Entwuerfe"));
        session.logout().expect("LOGOUT");
        let _ = handle.join();
    }

    /// Production `connect()` refuses a schema-drifted TLS kind loudly
    /// — there is no plaintext arm to fall into.
    #[test]
    fn connect_has_no_plaintext_arm() {
        let mut inbox =
            crate::mail::external::tests::test_inbox("X1", "p1", "rosita@example.com");
        inbox.tls = "plaintext".to_string();
        let err = connect(&inbox, None).expect_err("refused");
        assert!(err.contains("unsupported tls kind"), "{err}");
    }

    /// #31.6: archiving a Gmail message resolves to the provider's
    /// `[Gmail]/All Mail` (vs `Archive` / `INBOX.Archive` elsewhere), and
    /// that resolved destination rides back in `ManageOutcome.folder` so
    /// the CLI success line can say `archived → [Gmail]/All Mail`.
    /// Scripted over the loopback mock: LIST → STATUS → SELECT INBOX →
    /// UID MOVE, never an EXPUNGE. No real Gmail, no network.
    #[test]
    fn archive_resolves_and_returns_gmail_all_mail_destination() {
        let (port, handle) = spawn_gmail_manage_mock();
        let mut session = plaintext_session(port, "app-password").expect("login");
        let tok = external::encode_uid_token(777, 42);
        let out = manage_on_session(&mut session, &ManageOp::Archive { uid_token: &tok })
            .expect("archive");
        assert_eq!(
            out.folder.as_deref(),
            Some("[Gmail]/All Mail"),
            "Gmail archive lands in All Mail and that destination is surfaced",
        );
        session.logout().expect("LOGOUT");
        let seen = handle.join().expect("mock thread");
        // Archive was a MOVE to All Mail — never an EXPUNGE.
        assert!(
            seen.iter().any(|l| {
                let u = l.to_ascii_uppercase();
                u.contains("UID MOVE") && l.contains("[Gmail]/All Mail")
            }),
            "{seen:?}",
        );
        assert!(
            !seen.iter().any(|l| l.to_ascii_uppercase().contains("EXPUNGE")),
            "{seen:?}",
        );
    }

    /// Mailbox after a tagged STATUS/SELECT. The imap crate always quotes,
    /// including names like `"[Gmail]/All Mail"`.
    fn mailbox_arg(line: &str) -> String {
        let rest = line.splitn(3, ' ').nth(2).unwrap_or("").trim_start();
        if let Some(inner) = rest.strip_prefix('"') {
            let mut out = String::new();
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => {
                        if let Some(n) = chars.next() {
                            out.push(n);
                        }
                    }
                    '"' => break,
                    _ => out.push(c),
                }
            }
            out
        } else {
            rest.split_whitespace().next().unwrap_or("").to_string()
        }
    }

    fn reply_status_uidvalidity(w: &mut impl Write, tag: &str, mailbox: &str, validity: u32) {
        let quoted = mailbox.replace('\\', "\\\\").replace('"', "\\\"");
        w.write_all(format!("* STATUS \"{quoted}\" (UIDVALIDITY {validity})\r\n").as_bytes())
            .unwrap();
        w.write_all(format!("{tag} OK STATUS done\r\n").as_bytes()).unwrap();
    }

    /// A Gmail-shaped scripted IMAP: LIST advertises `[Gmail]/All Mail`
    /// (SPECIAL-USE `\All`, NOT `\Archive` — the pick falls to the common
    /// name), STATUS reports UIDVALIDITY (INBOX=777), then SELECT INBOX,
    /// UID MOVE completes. Returns the command lines it saw.
    fn spawn_gmail_manage_mock() -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut seen: Vec<String> = Vec::new();
            w.write_all(b"* OK mock Gmail IMAP4rev1 ready\r\n").unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let tag = line.split_whitespace().next().unwrap_or("*").to_string();
                let verb = line.split_whitespace().nth(1).unwrap_or("").to_ascii_uppercase();
                match verb.as_str() {
                    "LOGIN" => {
                        w.write_all(format!("{tag} OK LOGIN done\r\n").as_bytes()).unwrap();
                    }
                    "LIST" => {
                        w.write_all(
                            b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                              * LIST (\\HasNoChildren \\All) \"/\" \"[Gmail]/All Mail\"\r\n\
                              * LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Trash\"\r\n",
                        )
                        .unwrap();
                        w.write_all(format!("{tag} OK LIST done\r\n").as_bytes()).unwrap();
                    }
                    "STATUS" => {
                        let folder = mailbox_arg(&line);
                        let validity = if folder.eq_ignore_ascii_case("INBOX") {
                            777
                        } else if folder.contains("All Mail") {
                            11
                        } else {
                            12
                        };
                        reply_status_uidvalidity(&mut w, &tag, &folder, validity);
                    }
                    "SELECT" => {
                        // Per-folder UIDVALIDITY: Inbox tokens (`uid:777:…`)
                        // must not collide with All Mail / Trash.
                        let folder = mailbox_arg(&line);
                        let validity = if folder.eq_ignore_ascii_case("INBOX") {
                            777
                        } else if folder.contains("All Mail") {
                            11
                        } else {
                            12
                        };
                        w.write_all(
                            format!(
                                "* 3 EXISTS\r\n\
                                 * 0 RECENT\r\n\
                                 * OK [UIDVALIDITY {validity}] UIDs valid\r\n\
                                 * OK [UIDNEXT 99] Predicted next UID\r\n"
                            )
                            .as_bytes(),
                        )
                        .unwrap();
                        w.write_all(
                            format!("{tag} OK [READ-WRITE] SELECT done\r\n").as_bytes(),
                        )
                        .unwrap();
                    }
                    "UID" => {
                        // `... UID MOVE <uid> "<folder>"` → completed.
                        w.write_all(format!("{tag} OK MOVE completed\r\n").as_bytes()).unwrap();
                    }
                    "LOGOUT" => {
                        w.write_all(b"* BYE mock done\r\n").unwrap();
                        w.write_all(format!("{tag} OK LOGOUT done\r\n").as_bytes()).unwrap();
                        break;
                    }
                    other => panic!("gmail mock got unexpected command '{other}': {line}"),
                }
            }
            seen
        });
        (port, handle)
    }

    /// Scripted IMAP for folder-aware FETCH: LIST INBOX (validity 1) +
    /// `[Gmail]/All Mail` (validity 11). FETCH returns a tiny RFC822
    /// only after All Mail is selected. Collision mode: both folders
    /// report the same UIDVALIDITY.
    fn spawn_folder_fetch_mock(
        all_mail_validity: u32,
        inbox_validity: u32,
        body: &'static [u8],
    ) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut seen: Vec<String> = Vec::new();
            w.write_all(b"* OK mock folder IMAP4rev1 ready\r\n").unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let tag = line.split_whitespace().next().unwrap_or("*").to_string();
                let verb = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_ascii_uppercase();
                match verb.as_str() {
                    "LOGIN" => {
                        w.write_all(format!("{tag} OK LOGIN done\r\n").as_bytes()).unwrap();
                    }
                    "LIST" => {
                        w.write_all(
                            b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n\
                              * LIST (\\HasChildren \\Noselect) \"/\" \"[Gmail]\"\r\n\
                              * LIST (\\HasNoChildren) \"/\" \"[Gmail]/All Mail\"\r\n",
                        )
                        .unwrap();
                        w.write_all(format!("{tag} OK LIST done\r\n").as_bytes()).unwrap();
                    }
                    "STATUS" => {
                        let folder = mailbox_arg(&line);
                        let validity = if folder.eq_ignore_ascii_case("INBOX") {
                            inbox_validity
                        } else {
                            all_mail_validity
                        };
                        reply_status_uidvalidity(&mut w, &tag, &folder, validity);
                    }
                    "SELECT" => {
                        let folder = mailbox_arg(&line);
                        let validity = if folder.eq_ignore_ascii_case("INBOX") {
                            inbox_validity
                        } else {
                            all_mail_validity
                        };
                        w.write_all(
                            format!(
                                "* 1 EXISTS\r\n\
                                 * 0 RECENT\r\n\
                                 * OK [UIDVALIDITY {validity}] UIDs valid\r\n\
                                 * OK [UIDNEXT 43] Predicted next UID\r\n"
                            )
                            .as_bytes(),
                        )
                        .unwrap();
                        w.write_all(
                            format!("{tag} OK [READ-WRITE] SELECT done\r\n").as_bytes(),
                        )
                        .unwrap();
                    }
                    "UID" => {
                        let sub = line
                            .split_whitespace()
                            .nth(2)
                            .unwrap_or("")
                            .to_ascii_uppercase();
                        if sub == "FETCH" {
                            let n = body.len();
                            w.write_all(
                                format!(
                                    "* 1 FETCH (UID 42 FLAGS () INTERNALDATE \"08-Jul-2026 10:15:00 +0000\" BODY[] {{{n}}}\r\n"
                                )
                                .as_bytes(),
                            )
                            .unwrap();
                            w.write_all(body).unwrap();
                            w.write_all(b")\r\n").unwrap();
                            w.write_all(format!("{tag} OK FETCH done\r\n").as_bytes()).unwrap();
                        } else if sub == "STORE" {
                            w.write_all(format!("{tag} OK STORE done\r\n").as_bytes()).unwrap();
                        } else {
                            panic!("folder mock unexpected UID {sub}: {line}");
                        }
                    }
                    "LOGOUT" => {
                        w.write_all(b"* BYE mock done\r\n").unwrap();
                        w.write_all(format!("{tag} OK LOGOUT done\r\n").as_bytes()).unwrap();
                        break;
                    }
                    other => panic!("folder mock got unexpected command '{other}': {line}"),
                }
            }
            seen
        });
        (port, handle)
    }

    const FETCH_FIXTURE: &[u8] = b"Subject: from all mail\r\n\r\nhi\r\n";

    #[test]
    fn fetch_raw_selects_all_mail_by_uidvalidity_not_inbox() {
        clear_validity_cache();
        let (port, handle) = spawn_folder_fetch_mock(11, 1, FETCH_FIXTURE);
        let mut session = plaintext_session(port, "app-password").expect("login");
        let raw = fetch_raw_on_session(&mut session, "uid:11:42", "t-all-mail")
            .expect("ok")
            .expect("found");
        assert_eq!(raw.raw, FETCH_FIXTURE);
        session.logout().expect("LOGOUT");
        let seen = handle.join().expect("mock thread");
        assert!(
            seen.iter().any(|l| l.to_ascii_uppercase().contains("STATUS") && l.contains("All Mail")),
            "must STATUS All Mail: {seen:?}"
        );
        assert!(
            seen.iter().any(|l| l.to_ascii_uppercase().contains("STATUS") && l.contains("INBOX")),
            "must STATUS INBOX: {seen:?}"
        );
        assert!(
            seen.iter().any(|l| l.contains("SELECT") && l.contains("All Mail")),
            "must SELECT All Mail: {seen:?}"
        );
        assert!(
            !seen.iter().any(|l| {
                let u = l.to_ascii_uppercase();
                u.contains("SELECT") && l.contains("INBOX") && !l.contains("All Mail")
            }),
            "must NOT SELECT INBOX: {seen:?}"
        );
    }

    #[test]
    fn fetch_raw_inbox_token_still_fetches() {
        clear_validity_cache();
        let (port, handle) = spawn_folder_fetch_mock(11, 1, FETCH_FIXTURE);
        let mut session = plaintext_session(port, "app-password").expect("login");
        let raw = fetch_raw_on_session(&mut session, "uid:1:42", "t-inbox")
            .expect("ok")
            .expect("found");
        assert_eq!(raw.raw, FETCH_FIXTURE);
        session.logout().expect("LOGOUT");
        let _ = handle.join();
    }

    #[test]
    fn fetch_raw_unmatched_validity_is_honest_hint_not_gone() {
        clear_validity_cache();
        let (port, handle) = spawn_folder_fetch_mock(11, 1, FETCH_FIXTURE);
        let mut session = plaintext_session(port, "app-password").expect("login");
        let err = fetch_raw_on_session(&mut session, "uid:99:1", "t-unmatched").expect_err("unmatched");
        assert!(err.contains("UIDVALIDITY 99"), "{err}");
        assert!(
            !err.contains("no longer on the server"),
            "never the inbox-only lie: {err}"
        );
        session.logout().expect("LOGOUT");
        let _ = handle.join();
    }

    #[test]
    fn fetch_raw_colliding_uidvalidity_fails_loud() {
        clear_validity_cache();
        // Both folders claim validity 11 — first-match would be wrong.
        let (port, handle) = spawn_folder_fetch_mock(11, 11, FETCH_FIXTURE);
        let mut session = plaintext_session(port, "app-password").expect("login");
        let err = fetch_raw_on_session(&mut session, "uid:11:42", "t-collide").expect_err("collision");
        assert!(err.contains("more than one mailbox"), "{err}");
        assert!(err.contains("INBOX"), "{err}");
        assert!(err.contains("[Gmail]/All Mail"), "{err}");
        session.logout().expect("LOGOUT");
        let seen = handle.join().expect("mock thread");
        assert!(
            seen.iter().any(|l| l.to_ascii_uppercase().contains("STATUS")),
            "collision must STATUS both folders: {seen:?}"
        );
        assert!(
            !seen.iter().any(|l| l.to_ascii_uppercase().contains("SELECT")),
            "collision must not SELECT first-match: {seen:?}"
        );
    }

    #[test]
    fn fetch_raw_skips_noselect_gmail_parent() {
        clear_validity_cache();
        let (port, handle) = spawn_folder_fetch_mock(11, 1, FETCH_FIXTURE);
        let mut session = plaintext_session(port, "app-password").expect("login");
        fetch_raw_on_session(&mut session, "uid:11:42", "t-noselect").expect("ok");
        session.logout().expect("LOGOUT");
        let seen = handle.join().expect("mock thread");
        assert!(
            !seen.iter().any(|l| {
                let u = l.to_ascii_uppercase();
                u.contains("STATUS") && l.contains("\"[Gmail]\"") && !l.contains("All Mail")
            }),
            "must not STATUS \\Noselect [Gmail]: {seen:?}"
        );
    }

    #[test]
    fn fetch_and_mark_is_one_select_then_store() {
        clear_validity_cache();
        let (port, handle) = spawn_folder_fetch_mock(11, 1, FETCH_FIXTURE);
        let mut session = plaintext_session(port, "app-password").expect("login");
        let raw = fetch_and_mark_on_session(&mut session, "uid:11:42", "t-one-session")
            .expect("ok")
            .expect("found");
        assert_eq!(raw.raw, FETCH_FIXTURE);
        session.logout().expect("LOGOUT");
        let seen = handle.join().expect("mock thread");
        let selects = seen
            .iter()
            .filter(|l| l.to_ascii_uppercase().contains("SELECT"))
            .count();
        let fetches = seen
            .iter()
            .filter(|l| {
                let u = l.to_ascii_uppercase();
                u.contains("UID") && u.contains("FETCH")
            })
            .count();
        let stores = seen
            .iter()
            .filter(|l| {
                let u = l.to_ascii_uppercase();
                u.contains("UID") && u.contains("STORE")
            })
            .count();
        assert_eq!(selects, 1, "one SELECT: {seen:?}");
        assert_eq!(fetches, 1, "one FETCH: {seen:?}");
        assert_eq!(stores, 1, "one STORE after FETCH: {seen:?}");
    }

    #[test]
    fn second_fetch_uses_validity_cache_no_second_list() {
        clear_validity_cache();
        let (port, handle) = spawn_folder_fetch_mock(11, 1, FETCH_FIXTURE);
        let mut session = plaintext_session(port, "app-password").expect("login");
        fetch_raw_on_session(&mut session, "uid:11:42", "t-cache").expect("ok");
        fetch_raw_on_session(&mut session, "uid:11:42", "t-cache").expect("ok");
        session.logout().expect("LOGOUT");
        let seen = handle.join().expect("mock thread");
        let lists = seen
            .iter()
            .filter(|l| l.split_whitespace().nth(1).map(|v| v.eq_ignore_ascii_case("LIST")).unwrap_or(false))
            .count();
        assert_eq!(lists, 1, "second read must not LIST again: {seen:?}");
        let selects = seen
            .iter()
            .filter(|l| l.to_ascii_uppercase().contains("SELECT"))
            .count();
        assert_eq!(selects, 2, "two SELECTs (one per fetch): {seen:?}");
    }

    // ── linked IMAP list: sequence page + 30-day SEARCH window ──────────

    struct ListMock {
        exists: u32,
        uidvalidity: u32,
        /// `None` = panic on SEARCH (D2 unfiltered path). `Some` = UID SEARCH
        /// returns these UIDs.
        search_uids: Option<Vec<u32>>,
        /// LIST shows a `\All` folder (`[Gmail]/All Mail`) beside INBOX.
        all_mail: bool,
    }

    fn parse_imap_set(s: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for part in s.split(',') {
            let part = part.trim();
            if part.is_empty() {
                continue;
            }
            if let Some((a, b)) = part.split_once(':') {
                let lo: u32 = a.parse().unwrap_or_else(|_| panic!("seq lo '{a}'"));
                let hi: u32 = b.parse().unwrap_or_else(|_| panic!("seq hi '{b}'"));
                out.extend(lo..=hi);
            } else {
                out.push(part.parse().unwrap_or_else(|_| panic!("seq '{part}'")));
            }
        }
        out
    }

    fn reply_header_fetches(w: &mut impl Write, tag: &str, items: &[(u32, u32)]) {
        for (seq, uid) in items {
            let headers = format!("From: sender{uid}@example.com\r\nSubject: msg {uid}\r\n\r\n");
            let n = headers.len();
            w.write_all(
                format!(
                    "* {seq} FETCH (UID {uid} FLAGS () INTERNALDATE \"08-Jul-2026 12:00:00 +0000\" BODY[HEADER] {{{n}}}\r\n"
                )
                .as_bytes(),
            )
            .unwrap();
            w.write_all(headers.as_bytes()).unwrap();
            w.write_all(b")\r\n").unwrap();
        }
        w.write_all(format!("{tag} OK FETCH done\r\n").as_bytes())
            .unwrap();
    }

    fn spawn_list_mock(cfg: ListMock) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut seen: Vec<String> = Vec::new();
            w.write_all(b"* OK mock list IMAP4rev1 ready\r\n").unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let tag = line.split_whitespace().next().unwrap_or("*").to_string();
                let verb = line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("")
                    .to_ascii_uppercase();
                match verb.as_str() {
                    "LOGIN" => {
                        w.write_all(format!("{tag} OK LOGIN done\r\n").as_bytes())
                            .unwrap();
                    }
                    "LIST" => {
                        w.write_all(b"* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n").unwrap();
                        w.write_all(b"* LIST (\\HasNoChildren) \"/\" \"Quotes\"\r\n").unwrap();
                        if cfg.all_mail {
                            w.write_all(b"* LIST (\\HasNoChildren \\All) \"/\" \"[Gmail]/All Mail\"\r\n").unwrap();
                        }
                        w.write_all(format!("{tag} OK LIST done\r\n").as_bytes()).unwrap();
                    }
                    "SELECT" => {
                        w.write_all(
                            format!(
                                "* {} EXISTS\r\n\
                                 * 0 RECENT\r\n\
                                 * OK [UIDVALIDITY {}] UIDs valid\r\n\
                                 * OK [UIDNEXT {}] Predicted next UID\r\n\
                                 {tag} OK [READ-WRITE] SELECT done\r\n",
                                cfg.exists,
                                cfg.uidvalidity,
                                cfg.exists.saturating_add(1),
                            )
                            .as_bytes(),
                        )
                        .unwrap();
                    }
                    "FETCH" => {
                        let set = line.split_whitespace().nth(2).unwrap_or("");
                        let seqs = parse_imap_set(set);
                        let items: Vec<(u32, u32)> = seqs.into_iter().map(|s| (s, s)).collect();
                        reply_header_fetches(&mut w, &tag, &items);
                    }
                    "UID" => {
                        let sub = line
                            .split_whitespace()
                            .nth(2)
                            .unwrap_or("")
                            .to_ascii_uppercase();
                        if sub == "SEARCH" {
                            let Some(uids) = cfg.search_uids.as_ref() else {
                                panic!("unfiltered list must not SEARCH: {line}");
                            };
                            let body = uids
                                .iter()
                                .map(u32::to_string)
                                .collect::<Vec<_>>()
                                .join(" ");
                            w.write_all(format!("* SEARCH {body}\r\n").as_bytes())
                                .unwrap();
                            w.write_all(format!("{tag} OK SEARCH done\r\n").as_bytes())
                                .unwrap();
                        } else if sub == "FETCH" {
                            let set = line.split_whitespace().nth(3).unwrap_or("");
                            let uids = parse_imap_set(set);
                            let items: Vec<(u32, u32)> = uids.into_iter().map(|u| (u, u)).collect();
                            reply_header_fetches(&mut w, &tag, &items);
                        } else {
                            panic!("list mock unexpected UID {sub}: {line}");
                        }
                    }
                    "SEARCH" => panic!("must not sequence SEARCH: {line}"),
                    "LOGOUT" => {
                        w.write_all(b"* BYE mock done\r\n").unwrap();
                        w.write_all(format!("{tag} OK LOGOUT done\r\n").as_bytes())
                            .unwrap();
                        break;
                    }
                    other => panic!("list mock unexpected command '{other}': {line}"),
                }
            }
            seen
        });
        (port, handle)
    }

    fn run_list(
        cfg: ListMock,
        filter: &ListFilter,
        limit: usize,
        now: i64,
    ) -> (Result<Vec<EmailSummary>, ListError>, Vec<String>) {
        let (port, handle) = spawn_list_mock(cfg);
        let mut session = plaintext_session(port, "app-password").expect("login");
        let out = list_on_session(&mut session, "list-test", filter, limit, now);
        let _ = session.logout();
        let seen = handle.join().expect("mock thread");
        (out, seen)
    }

    fn line_is_search(line: &str) -> bool {
        let u = line.to_ascii_uppercase();
        let rest: Vec<&str> = u.split_whitespace().skip(1).collect();
        rest.first().is_some_and(|v| *v == "SEARCH")
            || (rest.first().is_some_and(|v| *v == "UID")
                && rest.get(1).is_some_and(|v| *v == "SEARCH"))
    }

    fn line_is_uid_fetch(line: &str) -> bool {
        let u = line.to_ascii_uppercase();
        let rest: Vec<&str> = u.split_whitespace().skip(1).collect();
        rest.first().is_some_and(|v| *v == "UID") && rest.get(1).is_some_and(|v| *v == "FETCH")
    }

    fn line_is_seq_fetch(line: &str) -> bool {
        let u = line.to_ascii_uppercase();
        let rest: Vec<&str> = u.split_whitespace().skip(1).collect();
        rest.first().is_some_and(|v| *v == "FETCH")
    }

    #[test]
    fn unfiltered_page0_sequence_fetches_last_limit_no_search() {
        let (out, seen) = run_list(
            ListMock {
                exists: 10,
                uidvalidity: 7,
                search_uids: None,
                all_mail: false,
            },
            &ListFilter::default(),
            3,
            1_800_000_000,
        );
        let msgs = out.expect("list ok");
        assert_eq!(msgs.len(), 3, "last 3 of 10: {msgs:?}");
        assert!(
            !seen.iter().any(|l| line_is_search(l)),
            "D2 must not SEARCH: {seen:?}"
        );
        let fetch = seen
            .iter()
            .find(|l| line_is_seq_fetch(l))
            .expect("sequence FETCH");
        assert!(
            fetch.contains("8:10") || fetch.contains("8:10"),
            "FETCH last limit 8:10: {fetch}"
        );
        assert!(
            !seen.iter().any(|l| line_is_uid_fetch(l)),
            "must not UID FETCH: {seen:?}"
        );
    }

    #[test]
    fn unfiltered_offset_2000_limit_1_exists_60000_fetches_seq_58000() {
        let (out, seen) = run_list(
            ListMock {
                exists: 60_000,
                uidvalidity: 7,
                search_uids: None,
                all_mail: false,
            },
            &ListFilter {
                offset: 2000,
                ..Default::default()
            },
            1,
            1_800_000_000,
        );
        let msgs = out.expect("list ok");
        assert_eq!(msgs.len(), 1);
        assert!(
            !seen.iter().any(|l| line_is_search(l)),
            "must not SEARCH: {seen:?}"
        );
        assert!(
            !seen.iter().any(|l| line_is_uid_fetch(l)),
            "NOT UID FETCH 58000: {seen:?}"
        );
        let fetch = seen
            .iter()
            .find(|l| line_is_seq_fetch(l))
            .expect("sequence FETCH");
        let set = fetch.split_whitespace().nth(2).expect("seq set");
        assert_eq!(set, "58000", "FETCH 58000 sequence: {fetch}");
    }

    #[test]
    fn unfiltered_offset_past_exists_is_empty_ok_not_engine() {
        let (out, seen) = run_list(
            ListMock {
                exists: 5,
                uidvalidity: 7,
                search_uids: None,
                all_mail: false,
            },
            &ListFilter {
                offset: 5,
                ..Default::default()
            },
            1,
            1_800_000_000,
        );
        match out {
            Ok(msgs) => assert!(msgs.is_empty(), "empty page: {msgs:?}"),
            Err(e) => panic!("offset>=exists must not be #38 engine error: {e}"),
        }
        assert!(!seen.iter().any(|l| line_is_search(l)), "{seen:?}");
        assert!(
            !seen
                .iter()
                .any(|l| line_is_seq_fetch(l) || line_is_uid_fetch(l)),
            "{seen:?}"
        );
    }

    #[test]
    fn unfiltered_exists_zero_is_empty_ok() {
        let (out, seen) = run_list(
            ListMock {
                exists: 0,
                uidvalidity: 7,
                search_uids: None,
                all_mail: false,
            },
            &ListFilter::default(),
            25,
            1_800_000_000,
        );
        match out {
            Ok(msgs) => assert!(msgs.is_empty(), "{msgs:?}"),
            Err(e) => panic!("exists==0 must be empty ok: {e}"),
        }
        assert!(!seen.iter().any(|l| line_is_search(l)), "{seen:?}");
    }

    #[test]
    fn from_no_dates_searches_since_not_all_no_before_today() {
        let now = 1_800_000_000;
        let filter = ListFilter {
            from: Some("alice@example.com".to_string()),
            ..Default::default()
        };
        let (out, seen) = run_list(
            ListMock {
                exists: 10,
                uidvalidity: 7,
                search_uids: Some(vec![42]),
                all_mail: false,
            },
            &filter,
            25,
            now,
        );
        let msgs = out.expect("list ok");
        assert_eq!(msgs.len(), 1, "hit: {msgs:?}");
        let search = seen.iter().find(|l| line_is_search(l)).expect("UID SEARCH");
        let u = search.to_ascii_uppercase();
        assert!(u.contains("UID SEARCH"), "{search}");
        assert!(search.contains("FROM"), "{search}");
        assert!(search.contains("SINCE "), "SINCE not ALL: {search}");
        assert!(!u.contains(" ALL"), "must not SEARCH ALL: {search}");
        assert!(!search.contains("BEFORE "), "no BEFORE today: {search}");
        assert!(
            search.contains(&imap_date(now - LINKED_LIST_WINDOW_SECS)),
            "SINCE now-30d: {search}"
        );
        let w = linked_list_search_window(&filter, now)
            .expect("ok")
            .expect("window");
        assert!(w.injected);
        let window_json = w.to_json();
        assert_eq!(window_json["injected"], true);
        // Hint is what CLI prints on this hit (and on a miss).
        let hint = window_json["hint"].as_str().expect("hint");
        let since_ymd = unix_ymd(now - LINKED_LIST_WINDOW_SECS);
        assert!(hint.contains("searched last 30 days"), "{hint}");
        assert!(hint.contains(&since_ymd), "actual since date: {hint}");
        assert!(hint.contains("through now"), "{hint}");
        assert!(
            hint.contains("pass --since/--before to move the window"),
            "{hint}"
        );
    }

    #[test]
    fn since_2017_no_before_is_usage_no_search() {
        let after = crate::mail::messages::parse_date_bound("2017-03-01", 0).expect("2017-03-01");
        let now =
            crate::mail::messages::parse_date_bound("2026-08-25", 0).expect("2026-08-25");
        let filter = ListFilter {
            after_unix: Some(after),
            ..Default::default()
        };
        let (out, seen) = run_list(
            ListMock {
                exists: 10,
                uidvalidity: 7,
                search_uids: None, // panic if SEARCH runs
                all_mail: false,
            },
            &filter,
            25,
            now,
        );
        match out {
            Err(ListError::Usage(hint)) => {
                assert!(hint.contains("2017-03-01"), "{hint}");
                assert!(hint.contains("through now"), "{hint}");
                assert!(
                    hint.contains("--since 2017-03-01 --before 2017-04-01"),
                    "{hint}"
                );
            }
            other => panic!("expected Usage 400, got {other:?}"),
        }
        assert!(
            !seen.iter().any(|l| line_is_search(l)),
            "must not IMAP SEARCH: {seen:?}"
        );
    }

    #[test]
    fn since_7d_no_before_searches_since_omits_before() {
        let now =
            crate::mail::messages::parse_date_bound("2026-08-25", 0).expect("2026-08-25");
        let after = crate::mail::messages::parse_date_bound("7d", now).expect("7d");
        let filter = ListFilter {
            after_unix: Some(after),
            ..Default::default()
        };
        let (out, seen) = run_list(
            ListMock {
                exists: 10,
                uidvalidity: 7,
                search_uids: Some(vec![42]),
                all_mail: false,
            },
            &filter,
            25,
            now,
        );
        let msgs = out.expect("list ok");
        assert_eq!(msgs.len(), 1);
        let search = seen.iter().find(|l| line_is_search(l)).expect("UID SEARCH");
        assert!(
            search.contains(&format!("SINCE {}", imap_date(after))),
            "{search}"
        );
        assert!(!search.contains("BEFORE "), "no IMAP BEFORE: {search}");
    }

    #[test]
    fn since_and_before_one_month_searches_both_bounds() {
        let after = crate::mail::messages::parse_date_bound("2017-03-01", 0).expect("2017-03-01");
        let before =
            crate::mail::messages::parse_date_bound("2017-03-31", 0).expect("2017-03-31");
        let now =
            crate::mail::messages::parse_date_bound("2026-08-25", 0).expect("2026-08-25");
        let filter = ListFilter {
            after_unix: Some(after),
            before_unix: Some(before),
            ..Default::default()
        };
        let (out, seen) = run_list(
            ListMock {
                exists: 10,
                uidvalidity: 7,
                search_uids: Some(vec![]),
                all_mail: false,
            },
            &filter,
            25,
            now,
        );
        let msgs = out.expect("empty in window is ok");
        assert!(msgs.is_empty());
        let search = seen.iter().find(|l| line_is_search(l)).expect("UID SEARCH");
        assert!(search.contains("SINCE 1-Mar-2017"), "{search}");
        assert!(search.contains("BEFORE 31-Mar-2017"), "{search}");
    }

    #[test]
    fn search_1001_uids_is_usage_before_skip_take_no_summaries() {
        let uids: Vec<u32> = (1..=1001).collect();
        let (out, seen) = run_list(
            ListMock {
                exists: 5000,
                uidvalidity: 7,
                search_uids: Some(uids),
                all_mail: false,
            },
            &ListFilter {
                from: Some("alice@example.com".to_string()),
                ..Default::default()
            },
            25,
            1_800_000_000,
        );
        match out {
            Err(ListError::Usage(hint)) => {
                assert!(hint.contains("1001"), "{hint}");
                assert!(hint.contains("1000"), "{hint}");
                assert!(hint.contains("narrow --since/--before"), "{hint}");
            }
            other => panic!("expected Usage 400, got {other:?}"),
        }
        assert!(
            !seen
                .iter()
                .any(|l| line_is_uid_fetch(l) || line_is_seq_fetch(l)),
            "must not FETCH summaries after 1001 cap: {seen:?}"
        );
    }

    #[test]
    fn wait_since_unix_skips_d3_window() {
        let since = 1_700_000_000;
        let now = 1_800_000_000;
        let filter = ListFilter {
            from: Some("codes@example.com".to_string()),
            since_unix: Some(since),
            ..Default::default()
        };
        let (out, seen) = run_list(
            ListMock {
                exists: 10,
                uidvalidity: 7,
                search_uids: Some(vec![9]),
                all_mail: false,
            },
            &filter,
            20,
            now,
        );
        let msgs = out.expect("wait list ok");
        assert_eq!(msgs.len(), 1);
        let search = seen.iter().find(|l| line_is_search(l)).expect("UID SEARCH");
        assert!(
            search.contains(&format!("SINCE {}", imap_date(since))),
            "{search}"
        );
        assert!(
            !search.contains(&imap_date(now - LINKED_LIST_WINDOW_SECS)),
            "must not inject now-30d: {search}"
        );
        assert!(
            !search.contains("BEFORE "),
            "wait does not inject BEFORE: {search}"
        );
    }

    /// The SELECT line's mailbox, from what the mock saw.
    fn selected(seen: &[String]) -> Vec<String> {
        seen.iter()
            .filter(|l| l.split_whitespace().nth(1).is_some_and(|v| v.eq_ignore_ascii_case("SELECT")))
            .map(|l| mailbox_arg(l))
            .collect()
    }

    #[test]
    fn every_folder_search_uses_the_all_folder_and_names_it() {
        let (out, seen) = run_list(
            ListMock { exists: 10, uidvalidity: 7, search_uids: Some(vec![9]), all_mail: true },
            &ListFilter {
                query: Some("quote".to_string()),
                after_unix: Some(1_800_000_000 - 86_400),
                folder: MailFolder::All,
                ..Default::default()
            },
            20,
            1_800_000_000,
        );
        let msgs = out.expect("search ok");
        assert_eq!(msgs.len(), 1);
        assert_eq!(selected(&seen), vec!["[Gmail]/All Mail".to_string()], "{seen:?}");
        assert_eq!(msgs[0].folder.as_deref(), Some("[Gmail]/All Mail"));
    }

    #[test]
    fn every_folder_search_without_an_all_folder_stays_in_the_inbox_and_says_so() {
        let (out, seen) = run_list(
            ListMock { exists: 10, uidvalidity: 7, search_uids: Some(vec![9]), all_mail: false },
            &ListFilter {
                query: Some("quote".to_string()),
                after_unix: Some(1_800_000_000 - 86_400),
                folder: MailFolder::All,
                ..Default::default()
            },
            20,
            1_800_000_000,
        );
        let msgs = out.expect("search ok");
        assert_eq!(selected(&seen), vec!["INBOX".to_string()], "{seen:?}");
        assert_eq!(msgs[0].folder.as_deref(), Some("INBOX"));
    }

    #[test]
    fn an_every_folder_search_says_when_only_the_inbox_was_searched() {
        let f = ListFilter {
            query: Some("nothing".to_string()),
            after_unix: Some(1_800_000_000 - 86_400),
            folder: MailFolder::All,
            ..Default::default()
        };
        let search = |all_mail: bool| {
            let (port, handle) =
                spawn_list_mock(ListMock { exists: 10, uidvalidity: 7, search_uids: Some(vec![]), all_mail });
            let mut session = plaintext_session(port, "app-password").expect("login");
            let out = list_on_session_scoped(&mut session, "list-test", &f, 20, 1_800_000_000);
            let _ = session.logout();
            handle.join().expect("mock thread");
            out.expect("search ok")
        };
        // No \All folder, and nothing found: the note comes with the answer.
        let (found, note) = search(false);
        assert!(found.is_empty());
        assert_eq!(note.as_deref(), Some(INBOX_ONLY_NOTE));
        // With All Mail: every folder, no note.
        let (found, note) = search(true);
        assert!(found.is_empty());
        assert_eq!(note, None);
        // A one-folder read never has one.
        let (port, handle) = spawn_list_mock(ListMock { exists: 10, uidvalidity: 7, search_uids: Some(vec![]), all_mail: false });
        let mut session = plaintext_session(port, "app-password").expect("login");
        let one = ListFilter { folder: MailFolder::Inbox, ..f.clone() };
        let out = list_on_session_scoped(&mut session, "list-test", &one, 20, 1_800_000_000);
        let _ = session.logout();
        handle.join().expect("mock thread");
        assert_eq!(out.expect("list ok").1, None);
    }

    #[test]
    fn a_one_folder_read_names_no_folder() {
        let (out, _) = run_list(
            ListMock { exists: 10, uidvalidity: 7, search_uids: None, all_mail: true },
            &ListFilter::default(),
            3,
            1_800_000_000,
        );
        assert!(out.expect("list ok").iter().all(|m| m.folder.is_none()));
    }

    // ── O2: SASL XOAUTH2 (no real network, no real Gmail) ───────────────

    use base64::engine::general_purpose::STANDARD as B64;
    use base64::Engine as _;

    const TEST_ACCESS_TOKEN: &str = "ya29.SENTINEL-ACCESS-TOKEN-do-not-leak";

    /// The SASL init string is byte-exact per prd §5a:
    /// `user=<user>^Aauth=Bearer <token>^A^A`.
    #[test]
    fn sasl_xoauth2_init_is_byte_exact() {
        let s = sasl_xoauth2_init("me@gmail.com", "TOK");
        assert_eq!(s, "user=me@gmail.com\x01auth=Bearer TOK\x01\x01");
        // Exactly three 0x01 bytes, in the right places; no trailing junk.
        assert_eq!(s.bytes().filter(|b| *b == 0x01).count(), 3);
        assert!(s.starts_with("user=me@gmail.com\u{1}auth=Bearer "));
        assert!(s.ends_with("\u{1}\u{1}"));
    }

    /// A scripted IMAP server speaking the XOAUTH2 AUTHENTICATE
    /// conversation. Captures the base64-DECODED SASL response for the
    /// test to assert. `reject=true` replays Google's error surface: the
    /// rejection rides a base64-JSON blob on a `+` continuation, NOT a
    /// plain `NO`.
    fn spawn_xoauth2_mock(reject: bool) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("read timeout");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut captured_sasl: Vec<u8> = Vec::new();
            w.write_all(b"* OK mock IMAP4rev1 ready\r\n").unwrap();
            // One command per connection: the client's AUTHENTICATE. A
            // client that hangs up first leaves nothing captured.
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                return captured_sasl;
            }
            let trimmed = line.trim_end().to_string();
            let mut parts = trimmed.split_whitespace();
            let tag = parts.next().unwrap_or("*").to_string();
            let verb = parts.next().unwrap_or("").to_ascii_uppercase();
            match verb.as_str() {
                "AUTHENTICATE" => {
                    assert_eq!(parts.next(), Some("XOAUTH2"), "wrong mechanism: {trimmed}");
                    // Empty challenge (regex `^\+ (.*)\r\n` → "").
                    w.write_all(b"+ \r\n").unwrap();
                    // The base64(SASL) response line.
                    let mut resp = String::new();
                    reader.read_line(&mut resp).expect("sasl line");
                    captured_sasl = B64.decode(resp.trim_end()).expect("base64 sasl");
                    if reject {
                        // Google's rejected-token surface: base64-JSON
                        // on a continuation, then the tagged NO.
                        let blob = br#"{"status":"400","schemes":"Bearer","scope":"https://mail.google.com/"}"#;
                        w.write_all(format!("+ {}\r\n", B64.encode(blob)).as_bytes()).unwrap();
                        // The client answers empty; consume it.
                        let mut empty = String::new();
                        reader.read_line(&mut empty).expect("empty response");
                        w.write_all(
                            format!("{tag} NO [AUTHENTICATIONFAILED] invalid credentials\r\n")
                                .as_bytes(),
                        )
                        .unwrap();
                    } else {
                        w.write_all(format!("{tag} OK authenticated\r\n").as_bytes()).unwrap();
                    }
                }
                other => panic!("mock got unexpected command '{other}': {trimmed}"),
            }
            captured_sasl
        });
        (port, handle)
    }

    /// The success path: `xoauth2_authenticate` speaks XOAUTH2 and the
    /// server sees EXACTLY the byte-exact SASL string with our token.
    #[test]
    fn xoauth2_authenticate_sends_exact_sasl_and_succeeds() {
        let (port, handle) = spawn_xoauth2_mock(false);
        let client = connect_plaintext_for_test("127.0.0.1", port).expect("connect");
        let session = xoauth2_authenticate(client, "rosita@gmail.com", TEST_ACCESS_TOKEN)
            .expect("XOAUTH2 login");
        drop(session);
        let sasl = handle.join().expect("mock thread");
        assert_eq!(
            sasl,
            format!("user=rosita@gmail.com\x01auth=Bearer {TEST_ACCESS_TOKEN}\x01\x01").into_bytes(),
            "the server must see the byte-exact XOAUTH2 SASL string"
        );
    }

    /// The rejection path: Google's base64-JSON error on a continuation
    /// (NOT a `NO`) maps to a clear re-link message — and the access
    /// token NEVER appears in that error.
    #[test]
    fn xoauth2_authenticate_classifies_token_rejection_without_leaking_token() {
        let (port, handle) = spawn_xoauth2_mock(true);
        let client = connect_plaintext_for_test("127.0.0.1", port).expect("connect");
        let err = xoauth2_authenticate(client, "rosita@gmail.com", TEST_ACCESS_TOKEN)
            .expect_err("token must be rejected");
        assert!(err.contains("re-linked"), "must instruct a re-link: {err}");
        assert!(err.contains("400"), "surfaces the XOAUTH2 status: {err}");
        assert!(
            !err.contains(TEST_ACCESS_TOKEN) && !err.contains("Bearer"),
            "the token/SASL must never ride the error: {err}"
        );
        // The server still saw the byte-exact SASL (auth was attempted).
        let sasl = handle.join().expect("mock thread");
        assert_eq!(
            sasl,
            format!("user=rosita@gmail.com\x01auth=Bearer {TEST_ACCESS_TOKEN}\x01\x01").into_bytes()
        );
    }

    // ── O2: the token fetch/refresh → SASL wiring (O1 mock HTTP) ─────────

    /// In-memory vault fake (no filesystem).
    #[derive(Default)]
    struct MemStore {
        map: Mutex<std::collections::HashMap<String, String>>,
    }
    impl crate::mail::secrets::SecretStore for MemStore {
        fn store(&self, kind: &str, secret: &str) -> Result<String, String> {
            let key = format!("mem_{kind}_{}", self.map.lock().unwrap().len());
            self.map.lock().unwrap().insert(key.clone(), secret.to_string());
            Ok(key)
        }
        fn resolve(&self, sref: &str) -> Result<Option<String>, String> {
            Ok(self.map.lock().unwrap().get(sref).cloned())
        }
        fn delete(&self, sref: &str) -> Result<(), String> {
            self.map.lock().unwrap().remove(sref);
            Ok(())
        }
        fn store_exact(&self, key: &str, secret: &str) -> Result<(), String> {
            self.map.lock().unwrap().insert(key.to_string(), secret.to_string());
            Ok(())
        }
    }

    /// One-shot HTTP fake returning a canned refresh reply (no network).
    struct OneShotHttp {
        body: String,
        calls: Mutex<usize>,
    }
    impl oauth::HttpClient for OneShotHttp {
        fn post_form(
            &self,
            _url: &str,
            _form: &[(&str, &str)],
        ) -> Result<oauth::HttpResponse, oauth::OauthError> {
            *self.calls.lock().unwrap() += 1;
            Ok(oauth::HttpResponse { status: 200, body: self.body.clone() })
        }
    }

    /// Drive the O1 engine's refresh path through a mock token endpoint,
    /// then feed the REFRESHED access token into the SASL builder — the
    /// end-to-end shape `oauth_login` uses, minus DB + real network. The
    /// refreshed token (not the stale one) lands in the SASL string.
    #[test]
    fn refresh_then_sasl_uses_the_fresh_token() {
        let store = MemStore::default();
        // Seed a stale bundle (expiry in the past → force a refresh).
        let seed = oauth::Tokens {
            access_token: "STALE-access".into(),
            refresh_token: Some("RT-1".into()),
            scope: Some("https://mail.google.com/".into()),
            token_type: "Bearer".into(),
            expires_in: 3600,
            id_token: None,
        };
        oauth::store_tokens(&store, "rowA", &seed, 0).expect("seed");

        let http = OneShotHttp {
            body: r#"{"access_token":"FRESH-access","expires_in":3600,"token_type":"Bearer"}"#
                .into(),
            calls: Mutex::new(0),
        };
        // now=10_000, stored expiry(=3600) is long past → refresh.
        let fresh = oauth::access_token_for(
            &store,
            "rowA",
            OauthProvider::Gmail,
            Some(3_600),
            10_000,
            None,
            None,
            &http,
        )
        .expect("access token");
        assert!(fresh.refreshed, "expiry in the past must refresh");
        assert_eq!(fresh.access_token, "FRESH-access");
        assert_eq!(*http.calls.lock().unwrap(), 1, "exactly one refresh call");

        let sasl = sasl_xoauth2_init("rosita@gmail.com", &fresh.access_token);
        assert_eq!(sasl, "user=rosita@gmail.com\x01auth=Bearer FRESH-access\x01\x01");
        assert!(!sasl.contains("STALE-access"), "the stale token must not ride the SASL");
    }
}

#[cfg(test)]
mod watch_tests {
    //! The mail watcher against a loopback IMAP server: what it asks for, and
    //! above all what it never asks for. Nothing here may set a flag.
    use super::*;
    use crate::mail::watch::store::Cursor;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    const HEADERS: &str = "From: Jane <jane@acme.test>\r\nSubject: Q4\r\nMessage-ID: <m8@acme.test>\r\nAuto-Submitted: auto-replied\r\nAuthentication-Results: mx.acme.test; dmarc=pass\r\n\r\n";

    /// One validity per EXAMINE, in turn. Returns the server's port and a
    /// handle that yields every command it saw.
    fn spawn(validities: Vec<u32>) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let h = std::thread::spawn(move || {
            let (stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut w = stream;
            let mut seen = Vec::new();
            let mut examines = 0usize;
            w.write_all(b"* OK ready\r\n").unwrap();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let line = line.trim_end().to_string();
                seen.push(line.clone());
                let tag = line.split_whitespace().next().unwrap_or("*").to_string();
                let verb = line.split_whitespace().nth(1).unwrap_or("").to_ascii_uppercase();
                match verb.as_str() {
                    "LOGIN" => w.write_all(format!("{tag} OK done\r\n").as_bytes()).unwrap(),
                    "EXAMINE" => {
                        let v = validities[examines.min(validities.len() - 1)];
                        examines += 1;
                        w.write_all(
                            format!("* 3 EXISTS\r\n* OK [UIDVALIDITY {v}] ok\r\n* OK [UIDNEXT 8] ok\r\n{tag} OK [READ-ONLY] done\r\n").as_bytes(),
                        )
                        .unwrap();
                    }
                    "UID" => {
                        // `n:*` answers the newest message even at or below n.
                        let stale = format!(
                            "* 2 FETCH (UID 5 INTERNALDATE \"10-Jun-2026 09:00:00 +0000\" BODY[HEADER] {{{}}}\r\n{HEADERS})\r\n",
                            HEADERS.len()
                        );
                        let fresh = format!(
                            "* 3 FETCH (UID 8 INTERNALDATE \"10-Jun-2026 10:00:00 +0000\" BODY[HEADER] {{{}}}\r\n{HEADERS})\r\n",
                            HEADERS.len()
                        );
                        w.write_all(stale.as_bytes()).unwrap();
                        w.write_all(fresh.as_bytes()).unwrap();
                        w.write_all(format!("{tag} OK done\r\n").as_bytes()).unwrap();
                    }
                    "LOGOUT" => {
                        w.write_all(format!("* BYE\r\n{tag} OK done\r\n").as_bytes()).unwrap();
                        break;
                    }
                    other => panic!("the watcher must not send {other}: {line}"),
                }
            }
            seen
        });
        (port, h)
    }

    fn session(port: u16) -> ImapSession {
        connect_plaintext_for_test("127.0.0.1", port)
            .expect("connect")
            .login("u", "p")
            .map_err(|(e, _)| e)
            .expect("login")
    }

    #[test]
    fn the_first_poll_sets_the_cursor_and_tells_nothing() {
        let (port, h) = spawn(vec![7]);
        let mut s = session(port);
        let mut cursor = Cursor::default();
        let got = watch_poll(&mut s, &mut cursor).expect("poll");
        assert!(got.is_empty(), "nothing before now is news");
        assert_eq!((cursor.uidvalidity, cursor.last_uid), (Some(7), Some(7)), "UIDNEXT 8 means the newest is 7");
        drop(s.logout());
        let seen = h.join().expect("server");
        assert!(!seen.iter().any(|l| l.contains("UID FETCH")), "{seen:?}");
    }

    #[test]
    fn a_poll_fetches_new_headers_with_peek_and_never_touches_a_flag() {
        let (port, h) = spawn(vec![7]);
        let mut s = session(port);
        let mut cursor = Cursor { uidvalidity: Some(7), last_uid: Some(5), ..Default::default() };
        let got = watch_poll(&mut s, &mut cursor).expect("poll");
        assert_eq!(got.len(), 1, "UID 5 came back only because of n:*");
        let m = &got[0];
        assert_eq!(m.email_id, external::encode_uid_token(7, 8));
        assert_eq!(m.rfc_message_id, "m8@acme.test");
        assert_eq!(m.from[0].email, "jane@acme.test");
        assert!(m.auto_submitted);
        assert_eq!(m.auth_lines, vec!["mx.acme.test; dmarc=pass".to_string()]);
        assert_eq!(cursor.last_uid, Some(8));
        drop(s.logout());
        let seen = h.join().expect("server");
        let fetch = seen.iter().find(|l| l.contains("UID FETCH")).expect("a fetch");
        assert!(fetch.contains("BODY.PEEK[HEADER]"), "{fetch}");
        assert!(fetch.contains("6:*"), "{fetch}");
        assert!(!seen.iter().any(|l| l.to_ascii_uppercase().contains(" SELECT ") || l.to_ascii_uppercase().contains("STORE")), "{seen:?}");
    }

    #[test]
    fn a_uidvalidity_change_resets_the_cursor_without_a_replay() {
        let (port, h) = spawn(vec![7, 9]);
        let mut s = session(port);
        let mut cursor = Cursor { uidvalidity: Some(7), last_uid: Some(7), ..Default::default() };
        let _ = watch_poll(&mut s, &mut cursor).expect("first");
        let got = watch_poll(&mut s, &mut cursor).expect("second");
        assert!(got.is_empty(), "a new generation is not a flood");
        assert_eq!((cursor.uidvalidity, cursor.last_uid), (Some(9), Some(7)));
        drop(s.logout());
        let _ = h.join().expect("server");
    }
}
