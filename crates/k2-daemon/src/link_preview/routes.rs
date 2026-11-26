//! `POST /cli/link-preview/fetch` (`prd-link-previews-v1` §4.1): a person
//! asks this server to fetch a link's page once and gets the preview back.
//!
//! - People only: the owner token, or a Connect login at Member and above.
//!   Agents are refused here (the route isn't on the passport allowlist);
//!   an agent asks for a preview of its own post (`linkPreview: "auto"`).
//!   App passes are refused (no catalog row, and the handler again).
//! - The owner's switch (`linkPreviews`, on by default) turns every fetch
//!   off for the box.
//! - A person gets 10 a second and 60 a minute; every caller at most 2 at
//!   once ([`PER_CALLER_SLOTS`]); the daemon at most 4 ([`super::MAX_SLOTS`]).
//! - The cache is per caller and URL ([`super::cache`]).
//! - Someone other than the owner gets one answer, `unreachable`, for a
//!   private address and for a name that doesn't resolve or connect, so
//!   the route can't map this box's network.

use std::collections::HashMap;
use std::sync::OnceLock;

use base64::Engine as _;
use serde_json::{json, Value};

use super::cache::{self, Cache};
use super::{Engine, FetchError, Fetched};
use crate::cli_response::CliResponse;
use crate::compute_routes::Who;
use crate::vault_fetch::RateLimiter;
use k2_core::connect_users::Role;

pub const FETCH: &str = "/cli/link-preview/fetch";
/// The request body (`{"url": …}`) at most.
pub const MAX_BODY: usize = 8 * 1024;
/// Fetches one caller may have running at once.
pub const PER_CALLER_SLOTS: usize = 2;

pub fn is_route(path: &str) -> bool {
    path == FETCH
}

/// Who a preview is fetched for: the cache key, the rate-limit key and
/// the log label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewCaller {
    Owner,
    Login(String),
    /// An agent's own post (`"auto"`), by workspace id.
    Agent(String),
}

impl PreviewCaller {
    pub fn key(&self) -> String {
        match self {
            PreviewCaller::Owner => "owner".into(),
            PreviewCaller::Login(u) => format!("login:{u}"),
            PreviewCaller::Agent(p) => format!("agent:{p}"),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            PreviewCaller::Owner => "owner",
            PreviewCaller::Login(_) => "login",
            PreviewCaller::Agent(_) => "agent",
        }
    }

    fn is_owner(&self) -> bool {
        matches!(self, PreviewCaller::Owner)
    }
}

/// A route answer, plus the `Retry-After` seconds for a 429.
pub struct Answer {
    pub resp: CliResponse,
    pub retry_after: Option<u64>,
}

impl From<CliResponse> for Answer {
    fn from(resp: CliResponse) -> Self {
        Answer { resp, retry_after: None }
    }
}

/// Is the owner's switch on (`linkPreviews`, default on)?
pub fn previews_on() -> bool {
    k2_core::app_settings::load().link_previews
}

pub const PERSON_PER_SECOND: usize = 10;
pub const PERSON_PER_MINUTE: usize = 60;
pub const AGENT_PER_MINUTE: usize = 10;

fn person_limits() -> &'static RateLimiter {
    static L: OnceLock<RateLimiter> = OnceLock::new();
    L.get_or_init(|| RateLimiter::new(PERSON_PER_SECOND, PERSON_PER_MINUTE))
}

/// An agent's `"auto"` posts: 10 a minute.
pub fn agent_limits() -> &'static RateLimiter {
    static L: OnceLock<RateLimiter> = OnceLock::new();
    L.get_or_init(|| RateLimiter::new(AGENT_PER_MINUTE, AGENT_PER_MINUTE))
}

/// One more person fetch (10 a second, 60 a minute)? Counted when yes.
pub fn allow_person(key: &str) -> bool {
    person_limits().allow_at(key, PERSON_PER_SECOND, PERSON_PER_MINUTE, std::time::Instant::now())
}

/// One more agent `"auto"` fetch (10 a minute)? Counted when yes.
pub fn allow_agent_auto(key: &str) -> bool {
    agent_limits().allow_at(key, AGENT_PER_MINUTE, AGENT_PER_MINUTE, std::time::Instant::now())
}

/// The per-caller fetch slots.
struct CallerSlots {
    held: parking_lot::Mutex<HashMap<String, usize>>,
}

struct CallerSlot<'a> {
    slots: &'a CallerSlots,
    key: String,
}

impl CallerSlots {
    fn take(&self, key: &str) -> Option<CallerSlot<'_>> {
        let mut m = self.held.lock();
        let n = m.entry(key.to_string()).or_insert(0);
        if *n >= PER_CALLER_SLOTS {
            return None;
        }
        *n += 1;
        Some(CallerSlot { slots: self, key: key.to_string() })
    }
}

impl Drop for CallerSlot<'_> {
    fn drop(&mut self) {
        let mut m = self.slots.held.lock();
        if let Some(n) = m.get_mut(&self.key) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.key);
            }
        }
    }
}

fn caller_slots() -> &'static CallerSlots {
    static S: OnceLock<CallerSlots> = OnceLock::new();
    S.get_or_init(|| CallerSlots { held: parking_lot::Mutex::new(HashMap::new()) })
}

fn previews_off() -> FetchError {
    FetchError { code: "previews_off", status: 403, reason: None, hint: "the owner has turned link previews off on this server".into() }
}

/// Fetch `url` for `caller` through the cache, the owner's switch and the
/// per-caller slots (the rate limit is the caller's: [`handle_fetch`] for
/// people, the post path for `"auto"`). Returns the preview and whether it
/// came from the cache. Every engine outcome but `busy` is cached.
pub fn fetch_for(caller: &PreviewCaller, url: &str, engine: &Engine, cache: &Cache) -> Result<(Fetched, bool), FetchError> {
    if !previews_on() {
        return Err(previews_off());
    }
    let key = caller.key();
    if let Some(hit) = cache.get(&key, url) {
        return hit.map(|f| (f, true));
    }
    let _slot = caller_slots().take(&key).ok_or_else(FetchError::busy)?;
    let out = engine.fetch_logged(caller.kind(), url);
    if !matches!(&out, Err(e) if e.code == "busy") {
        cache.put(&key, url, out.clone());
    }
    out.map(|f| (f, false))
}

/// What a caller other than the owner is told: a private address and an
/// unreachable name are one answer (`no_preview` / `unreachable`), so the
/// route can't be used to probe this box's network or its DNS.
pub fn public_error(e: FetchError, caller: &PreviewCaller) -> FetchError {
    if caller.is_owner() || !matches!(e.code, "address_not_allowed" | "upstream_error") {
        return e;
    }
    FetchError { code: "no_preview", status: 422, reason: Some("unreachable".into()), hint: "no preview for this link (unreachable)".into() }
}

fn status_line(status: u16) -> &'static str {
    match status {
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        405 => "405 Method Not Allowed",
        413 => "413 Payload Too Large",
        422 => "422 Unprocessable Entity",
        429 => "429 Too Many Requests",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        504 => "504 Gateway Timeout",
        _ => "500 Internal Server Error",
    }
}

fn refuse(status: u16, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status: status_line(status),
        content_type: "application/json",
        body: json!({ "ok": false, "code": code, "error": code, "hint": hint.into() }).to_string(),
    }
}

pub fn error_response(e: &FetchError) -> CliResponse {
    let mut body = json!({ "ok": false, "code": e.code, "error": e.code, "hint": e.hint });
    if let Some(r) = &e.reason {
        body["reason"] = json!(r);
    }
    CliResponse { status: status_line(e.status), content_type: "application/json", body: body.to_string() }
}

/// The 200 body: the §3 preview plus `image.base64` (the JPEG, for the
/// composing client's chip; never stored in a doc).
pub fn ok_response(f: &Fetched, cached: bool) -> CliResponse {
    let mut preview = serde_json::to_value(&f.preview).unwrap_or(Value::Null);
    if let (Some(p), Some(img)) = (&f.picture, preview.get_mut("image")) {
        img["base64"] = json!(base64::engine::general_purpose::STANDARD.encode(&p.jpeg));
    }
    CliResponse::ok_json(json!({ "ok": true, "cached": cached, "preview": preview }).to_string())
}

/// The refusal for a body over [`MAX_BODY`].
pub fn too_large() -> CliResponse {
    refuse(413, "usage", format!("the body is at most {} KiB: {{\"url\": \"https://…\"}}", MAX_BODY / 1024))
}

/// The person a TCP credential names, or the refusal.
pub fn person(who: &Who) -> Result<PreviewCaller, CliResponse> {
    match who {
        Who::Owner => Ok(PreviewCaller::Owner),
        Who::Login { username, role } if *role >= Role::Member => Ok(PreviewCaller::Login(username.clone())),
        Who::Login { .. } => Err(refuse(403, "forbidden", "link previews are for Members and above")),
        Who::Agent { .. } | Who::Shell { .. } => Err(refuse(
            403,
            "not_a_person",
            "agents don't fetch link previews here; ask for one on your own post: linkPreview \"auto\" on the Thread post",
        )),
        Who::Wrong => Err(refuse(403, "link_preview_refused", "App passes and API keys can't fetch link previews")),
        Who::Invalid => Err(refuse(401, "unauthorized", "sign in to this server first")),
    }
}

/// `POST /cli/link-preview/fetch` with `{"url": "<http(s) url>"}`.
pub fn handle_fetch(is_post: bool, who: Who, body: &[u8]) -> Answer {
    handle_fetch_with(is_post, who, body, Engine::global(), cache::global())
}

pub fn handle_fetch_with(is_post: bool, who: Who, body: &[u8], engine: &Engine, cache: &Cache) -> Answer {
    if !is_post {
        return CliResponse::method_not_allowed().into();
    }
    let caller = match person(&who) {
        Ok(c) => c,
        Err(r) => return r.into(),
    };
    if body.len() > MAX_BODY {
        return too_large().into();
    }
    let url = match serde_json::from_slice::<Value>(body).ok().as_ref().and_then(|v| v.get("url")).and_then(Value::as_str) {
        Some(u) if !u.trim().is_empty() => u.trim().to_string(),
        _ => return refuse(400, "usage", "send {\"url\": \"https://…\"}").into(),
    };
    if !previews_on() {
        return error_response(&previews_off()).into();
    }
    let key = caller.key();
    let now = std::time::Instant::now();
    if !person_limits().allow_at(&key, PERSON_PER_SECOND, PERSON_PER_MINUTE, now) {
        // The minute's cap means a longer wait than the second's.
        let minute_full = !person_limits().peek_at(&key, usize::MAX, PERSON_PER_MINUTE, now);
        return Answer {
            resp: refuse(429, "rate_limited", "too many link previews; wait a moment and try again"),
            retry_after: Some(if minute_full { 60 } else { 1 }),
        };
    }
    match fetch_for(&caller, &url, engine, cache) {
        Ok((f, cached)) => ok_response(&f, cached).into(),
        Err(e) => error_response(&public_error(e, &caller)).into(),
    }
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
