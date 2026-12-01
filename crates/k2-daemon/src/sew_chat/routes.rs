//! `/cli/sew/chat/*` — the agent routes of `k2 chat` (S30 K17), and the
//! shared request plumbing for `/cli/sew/approvals*` (K18,
//! [`super::routes_approvals`]).
//!
//! **Who is calling.** The house classifier (`compute_routes::Who`, built
//! by [`who_from_tcp`] / [`who_from_cell`]). The chat routes take a
//! passport only: a harness session (`Agent`) or a K2 shell tab (`Shell`),
//! both agent-level — a shell tab is never the owner here. The owner token
//! and Connect logins get 403 `agent_only` (people use the Sew app); app
//! passes / API keys 403 `wrong_credential`; nothing valid 401.
//! Identity never comes from the body: bodies deny unknown fields, so
//! `from`, `project`, `workspace` or `agent` are a 400.
//!
//! **Order of checks** (every route): caller → body/params → Sew on
//! (503 `chat_unavailable`) → any access at all (403 `not_granted`, about
//! the caller itself, not masked) → Sew resolves the target AS the agent
//! (a hidden target is Sew's masked 404, whatever the level) → the
//! Space's access row → level (403 `level_denied`, teaching) → approval
//! mode. "No row, no send": every write gets a `sew_chat_actions` row
//! before any Sew write; an insert failure is a 500 with nothing sent.
//!
//! Transports: the TCP dispatcher and the per-cell socket both refuse a GET
//! to a POST-only row with 405 before [`handle`] runs; [`handle`] checks
//! again. Handlers are blocking (DB + the blocking [`SewChat`] seam).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{json, Value};

use k2_core::sew_chat::person::{self, Person};
use k2_core::sew_chat::{self as core, store, Action, ApprovalMode, Level};

use super::sew::{self, ActAs, Addr, Channel, Message, NewMessage, SewChat, SewError};
use crate::cli_response::CliResponse;
use crate::compute_routes::Who;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

/// Largest request body (a 16 KiB message plus the envelope).
pub const MAX_BODY: usize = 64 * 1024;

/// Every Sew chat route (agent chat + approvals).
pub const ROUTES: &[&str] = &[
    "/cli/sew/approvals",
    "/cli/sew/approvals/approve",
    "/cli/sew/approvals/approve-batch",
    "/cli/sew/approvals/deny",
    "/cli/sew/approvals/policy",
    "/cli/sew/approvals/policy/set",
    "/cli/sew/chat/access",
    "/cli/sew/chat/channels",
    "/cli/sew/chat/delete",
    "/cli/sew/chat/dm",
    "/cli/sew/chat/edit",
    "/cli/sew/chat/messages",
    "/cli/sew/chat/outbox",
    "/cli/sew/chat/outbox/cancel",
    "/cli/sew/chat/read",
    "/cli/sew/chat/reply",
    "/cli/sew/chat/send",
    "/cli/sew/chat/spaces",
    "/cli/sew/chat/wait",
    "/cli/sew/chat/whoami",
];

/// POST-only rows (405 on GET).
pub const POST_ROUTES: &[&str] = &[
    "/cli/sew/approvals/approve",
    "/cli/sew/approvals/approve-batch",
    "/cli/sew/approvals/deny",
    "/cli/sew/approvals/policy/set",
    "/cli/sew/chat/delete",
    "/cli/sew/chat/dm",
    "/cli/sew/chat/edit",
    "/cli/sew/chat/outbox/cancel",
    "/cli/sew/chat/reply",
    "/cli/sew/chat/send",
];

/// Every Sew chat route: agent verbs and approvals (here), community
/// management (`routes_manage`), the admin plane and on-behalf opt-ins
/// (`routes_admin`), the delivery hub (`routes_hub`) and the owner's chat
/// sessions (`routes_owner_sessions`, a person's only).
pub fn all_routes() -> impl Iterator<Item = &'static str> {
    ROUTES
        .iter()
        .chain(super::routes_manage::ROUTES)
        .chain(super::routes_admin::ROUTES)
        .chain(super::routes_hub::ROUTES)
        .chain(super::routes_owner_sessions::ROUTES)
        .copied()
}

pub fn is_route(p: &str) -> bool {
    ROUTES.contains(&p)
        || super::routes_manage::ROUTES.contains(&p)
        || super::routes_admin::ROUTES.contains(&p)
        || super::routes_hub::ROUTES.contains(&p)
        || super::routes_owner_sessions::ROUTES.contains(&p)
}

pub fn is_post_route(p: &str) -> bool {
    POST_ROUTES.contains(&p)
        || super::routes_manage::POST_ROUTES.contains(&p)
        || super::routes_admin::POST_ROUTES.contains(&p)
        || super::routes_hub::POST_ROUTES.contains(&p)
        || super::routes_owner_sessions::POST_ROUTES.contains(&p)
}

/// Classify a TCP caller (the dispatcher's effective auth query).
pub fn who_from_tcp(query: &str, bearer: Option<&str>, owner_token: &str) -> Who {
    crate::compute_routes::who_from_tcp(query, bearer, owner_token)
}

/// Classify a per-cell socket caller (the bound session's passport).
pub fn who_from_cell(session_id: &str, principal: &crate::session_token::HookPrincipal) -> Who {
    crate::compute_routes::who_from_cell(session_id, principal)
}

// ── errors ───────────────────────────────────────────────────────────

/// A refusal: `{"ok":false,"error":{"code","hint",...details}}`.
#[derive(Debug, Clone)]
pub struct ChatErr {
    pub code: String,
    pub status: u16,
    pub hint: String,
    pub details: serde_json::Map<String, Value>,
}

impl ChatErr {
    pub fn new(code: &str, status: u16, hint: impl Into<String>) -> Self {
        Self { code: code.into(), status, hint: hint.into(), details: Default::default() }
    }

    pub fn with(mut self, k: &str, v: impl Into<Value>) -> Self {
        self.details.insert(k.into(), v.into());
        self
    }

    pub fn response(&self) -> CliResponse {
        let mut e = json!({ "code": self.code, "hint": self.hint });
        if !self.details.is_empty() {
            e["details"] = Value::Object(self.details.clone());
        }
        CliResponse {
            status: status_line(self.status),
            content_type: "application/json",
            body: json!({ "ok": false, "error": e }).to_string(),
        }
    }
}

pub type R<T> = Result<T, ChatErr>;

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        409 => "409 Conflict",
        410 => "410 Gone",
        413 => "413 Payload Too Large",
        422 => "422 Unprocessable Entity",
        429 => "429 Too Many Requests",
        501 => "501 Not Implemented",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

pub(crate) fn internal(e: impl std::fmt::Display) -> ChatErr {
    ChatErr::new("internal", 500, format!("chat store error: {e}"))
}

pub(crate) fn usage(hint: impl Into<String>) -> ChatErr {
    ChatErr::new("usage", 400, hint)
}

/// 413 for a body over [`MAX_BODY`].
pub fn too_large() -> CliResponse {
    ChatErr::new("too_large", 413, format!("request bodies here are at most {} KiB", MAX_BODY / 1024)).response()
}

/// 405 for a GET on a POST-only path.
pub fn method_not_allowed() -> CliResponse {
    ChatErr::new("method_not_allowed", 405, "POST required").response()
}

/// Sew's answer → K2's wire (Sew S30 §11.2). A 404 passes through with
/// Sew's hint unchanged (masked); nothing becomes more revealing.
pub(crate) fn sew_err(e: SewError) -> ChatErr {
    match (e.status, e.code.as_str()) {
        (404, _) => ChatErr::new("not_found", 404, e.hint),
        (403, "missing_permission" | "policy_denied") => {
            let mut c = ChatErr::new(
                &e.code,
                403,
                format!("{} — Sew roles decide where you can post; ask a human in the chat app", e.hint),
            );
            if let Some(r) = e.reason {
                c = c.with("sewReason", r);
            }
            c
        }
        (403, _) => ChatErr::new("chat_not_ready", 503, "your chat account is not active yet (Sew hasn't provisioned it) — retry later")
            .with("sewCode", e.code),
        (422, _) => {
            let mut c = ChatErr::new("invalid_state", 422, e.hint);
            if let Some(r) = e.reason {
                c = c.with("reason", r);
            }
            if let Some(f) = e.field {
                c = c.with("field", f);
            }
            c
        }
        (400, _) => ChatErr::new("usage", 400, e.hint),
        (413, _) => ChatErr::new("too_large", 413, e.hint),
        (409, _) => ChatErr::new(&e.code, 409, e.hint),
        (429, _) => {
            let mut c = ChatErr::new("rate_limited", 429, "Sew is rate-limiting you; wait and retry");
            if let Some(ms) = e.retry_after_ms {
                c = c.with("retryAfterMs", ms);
            }
            c
        }
        // The pinned Sew can't do this yet (e.g. a Space ban on 0.3.0):
        // say so plainly, never "try again".
        (501, _) => ChatErr::new("not_supported", 501, e.hint),
        _ => ChatErr::new("chat_unavailable", 503, "Sew didn't answer; try again shortly").with("sewStatus", e.status),
    }
}

// ── seams: clock, hooks, Sew ─────────────────────────────────────────

/// Seconds since the epoch (tests shift it to cross the 24 h expiry).
pub(crate) fn now() -> i64 {
    #[cfg(test)]
    {
        core::now_secs() + test_clock::offset()
    }
    #[cfg(not(test))]
    {
        core::now_secs()
    }
}

#[cfg(test)]
pub(crate) mod test_clock {
    use std::cell::Cell;
    thread_local! { static OFF: Cell<i64> = const { Cell::new(0) }; }
    pub(crate) fn set(secs: i64) {
        OFF.with(|c| c.set(secs));
    }
    pub(super) fn offset() -> i64 {
        OFF.with(Cell::get)
    }
}

/// Emit a hook event (and record it under test).
pub(crate) fn emit_hook(event: k2_core::agent_hooks::HookEvent, payload: Value) {
    #[cfg(test)]
    test_hooks::record(event.event_name(), &payload);
    k2_core::agent_hooks::emit(event, payload);
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::cell::RefCell;
    thread_local! { static SEEN: RefCell<Vec<(String, serde_json::Value)>> = const { RefCell::new(Vec::new()) }; }
    pub(super) fn record(name: &str, payload: &serde_json::Value) {
        SEEN.with(|s| s.borrow_mut().push((name.to_string(), payload.clone())));
    }
    pub(crate) fn take() -> Vec<(String, serde_json::Value)> {
        SEEN.with(|s| std::mem::take(&mut *s.borrow_mut()))
    }
}

/// Lazy expiry (24 h → denied by `system:expired`), with the decided hook
/// for each expired item. Runs before every queue read or decision.
pub(crate) fn expire_now(conn: &rusqlite::Connection) -> R<()> {
    for r in store::expire_due(conn, now()).map_err(internal)? {
        emit_hook(
            k2_core::agent_hooks::HookEvent::SewChatApprovalDecided,
            json!({"outboxId": r.id, "status": r.status, "decidedKind": r.decided_kind}),
        );
    }
    Ok(())
}

pub(crate) fn backend() -> R<std::sync::Arc<dyn SewChat>> {
    sew::backend().ok_or_else(|| ChatErr::new("chat_unavailable", 503, "Chat and voice are not set up on this server"))
}

/// The person this workspace's agent assists in chat (its S27 grant
/// `assistant:<person>`), or `None` for a coworker. Unreadable = 503: a
/// write never guesses who it speaks for.
pub(crate) fn assistant_of(project_id: &str) -> R<Option<Person>> {
    #[cfg(test)]
    if let Some(v) = test_assist::get(project_id) {
        return Ok(v);
    }
    person::assistant_of(project_id).map_err(|e| {
        ChatErr::new("chat_grant_unreadable", 503, format!("can't read this workspace's chat grant ({e}); nothing was sent"))
    })
}

#[cfg(test)]
pub(crate) mod test_assist {
    use super::Person;
    use std::cell::RefCell;
    use std::collections::HashMap;
    thread_local! { static M: RefCell<HashMap<String, Option<Person>>> = RefCell::new(HashMap::new()); }
    /// Make `project_id` an assistant of `p` (or a coworker with `None`).
    pub(crate) fn set(project_id: &str, p: Option<Person>) {
        M.with(|m| m.borrow_mut().insert(project_id.to_string(), p));
    }
    pub(crate) fn clear() {
        M.with(|m| m.borrow_mut().clear());
    }
    pub(super) fn get(project_id: &str) -> Option<Option<Person>> {
        M.with(|m| m.borrow().get(project_id).cloned())
    }
}

// ── caller ───────────────────────────────────────────────────────────

/// The agent workspace a chat request acts for.
#[derive(Debug, Clone)]
pub struct Caller {
    pub project_id: String,
    pub session_id: String,
    pub handle: String,
}

impl Caller {
    pub fn act_as(&self, on_behalf_of: Option<String>) -> ActAs {
        ActAs {
            workspace_uuid: self.project_id.to_ascii_lowercase(),
            k2_session: self.session_id.clone(),
            on_behalf_of,
            actor: None,
        }
    }
}

pub(crate) fn credential(who: &Who) -> R<()> {
    match who {
        Who::Invalid => Err(ChatErr::new("invalid_token", 401, "invalid or missing token")),
        Who::Wrong => Err(ChatErr::new("wrong_credential", 403, "app passes, API keys and stream tokens can't use chat")),
        _ => Ok(()),
    }
}

/// A chat caller: an agent or K2 shell-tab passport (agent-level).
pub(crate) fn caller(who: &Who) -> R<Caller> {
    credential(who)?;
    let Some((project_id, session_id)) = who.passport() else {
        return Err(ChatErr::new(
            "agent_only",
            403,
            concat!(
                cli_name!(),
                " chat is for agents (it runs as the agent's Sew member). People use the chat app; this server's chat and voice \
                 is `",
                cli_name!(),
                " hostchat`"
            ),
        ));
    };
    let ws = crate::compute_routes::ws_by_id(project_id)
        .ok_or_else(|| ChatErr::new("forbidden", 403, "your workspace is not registered"))?;
    Ok(Caller { project_id: ws.id, session_id: session_id.to_string(), handle: ws.handle })
}

// ── entry ────────────────────────────────────────────────────────────

/// Run one Sew chat route. The transport already refused a GET to a
/// POST-only path and an oversized body.
pub fn handle(path: &str, who: Who, body: &[u8], params: &HashMap<String, String>, is_post: bool) -> CliResponse {
    if is_post_route(path) && !is_post {
        return method_not_allowed();
    }
    let r = if path.starts_with("/cli/sew/approvals") {
        super::routes_approvals::handle(path, &who, body, params)
    } else if super::routes_owner_sessions::ROUTES.contains(&path) {
        super::routes_owner_sessions::handle(path, &who, body)
    } else if super::routes_hub::ROUTES.contains(&path) {
        super::routes_hub::handle(path, &who, body, params)
    } else if path.starts_with("/cli/sew/admin/") || path.starts_with("/cli/sew/on-behalf") {
        super::routes_admin::handle(path, &who, body, params)
    } else if path.starts_with("/cli/sew/chat/manage/") {
        super::routes_manage::handle(path, &who, body, params)
    } else {
        agent(path, &who, body, params)
    };
    match r {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(e) => e.response(),
    }
}

fn agent(path: &str, who: &Who, body: &[u8], params: &HashMap<String, String>) -> R<Value> {
    let c = caller(who)?;
    match path {
        "/cli/sew/chat/access" => access(&c),
        "/cli/sew/chat/whoami" => whoami(&c),
        "/cli/sew/chat/spaces" => spaces(&c),
        "/cli/sew/chat/channels" => channels(&c, params),
        "/cli/sew/chat/messages" => messages(&c, params),
        "/cli/sew/chat/read" => read(&c, params),
        "/cli/sew/chat/wait" => wait(&c, params),
        "/cli/sew/chat/outbox" => outbox(&c, params),
        "/cli/sew/chat/outbox/cancel" => outbox_cancel(&c, body),
        "/cli/sew/chat/send" => write_route(&c, Action::Send, body),
        "/cli/sew/chat/reply" => write_route(&c, Action::Reply, body),
        "/cli/sew/chat/dm" => write_route(&c, Action::Dm, body),
        "/cli/sew/chat/edit" => write_route(&c, Action::Edit, body),
        "/cli/sew/chat/delete" => write_route(&c, Action::Delete, body),
        _ => Err(ChatErr::new("not_found", 404, "no such chat route")),
    }
}

pub(crate) fn parse_body<T: for<'de> Deserialize<'de>>(body: &[u8]) -> R<T> {
    let b = if body.iter().all(u8::is_ascii_whitespace) { b"{}".as_slice() } else { body };
    serde_json::from_slice(b).map_err(|e| usage(format!("bad request body: {e}")))
}

pub(crate) fn param<'a>(p: &'a HashMap<String, String>, k: &str) -> Option<&'a str> {
    p.get(k).map(|s| s.trim()).filter(|s| !s.is_empty())
}

// ── access lookups ───────────────────────────────────────────────────

fn all_access(c: &Caller) -> R<Vec<store::Access>> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::list_access(&conn, &c.project_id).map_err(internal)
}

pub(crate) fn need_any_access(c: &Caller) -> R<Vec<store::Access>> {
    let all = all_access(c)?;
    if all.is_empty() {
        // No chat account at all (0.46.8, Rosson 2026-11-02): the broad
        // switch first, which brings the account and lets the agent make
        // its own Spaces; the `chat.account` card when the switch is on and
        // the account still isn't there.
        let manage = k2_core::workspace::settings::agents_can_manage_chat(&c.project_id);
        if !has_chat_grant(&c.project_id)? {
            if !manage {
                return Err(ChatErr::new(
                    "not_granted",
                    403,
                    format!(
                        "{h} has no chat account yet. To run chat for its Apps, it needs \"Manage chat and voice\", which also \
                         makes its chat account, and it then makes its own Spaces: {how}. Only to take part in chat, ask for the account \
                         alone instead of that line: {CLI_NAME} permission request chat.account scope=coworker --why \"<what you need it for>\"; \
                         a person then gives it a Space: {CLI_NAME} chat access grant <space> {h}",
                        h = c.handle,
                        how = manage_how(c)
                    ),
                )
                .with("chatManage", false));
            }
            return Err(ChatErr::new(
                "not_granted",
                403,
                format!(
                    "{h} has \"Manage chat and voice\" but no chat account ({PRODUCT_NAME} makes one by itself, unless a person removed or \
                     turned it off). Grant the agent chat access first (its own chat account, not a Space): {how}",
                    h = c.handle,
                    how = account_how(c)
                ),
            )
            .with("chatAccount", false));
        }
        if manage {
            return Err(ChatErr::new(
                "not_granted",
                403,
                format!(
                    "{h} has its chat account and no Space yet: make one ({CLI_NAME} chat space create <slug> --name \"<Name>\", --app <app> for an \
                     App's own), or a person gives it one ({CLI_NAME} chat access grant <space> {h})",
                    h = c.handle
                ),
            ));
        }
        return Err(ChatErr::new(
            "not_granted",
            403,
            concat!(
                "this workspace has no chat access — ask your human to grant it (",
                cli_name!(),
                " chat access grant <space> <workspace>)"
            ),
        ));
    }
    Ok(all)
}

/// The workspace has its own chat account (an enabled workspace `chat`
/// grant). Unreadable = 503: never a guess.
pub(crate) fn has_chat_grant(project_id: &str) -> R<bool> {
    person::has_chat_grant(project_id)
        .map_err(|e| ChatErr::new("chat_grant_unreadable", 503, format!("can't read this workspace's chat grant ({e})")))
}

/// A workspace's chat account as K2 knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChatAccount {
    /// K2's mirror holds its Sew member, active.
    Active,
    /// It has a chat grant, and Sew hasn't confirmed the member yet.
    Pending,
    /// No chat grant: no account.
    None,
}

/// `project_id`'s chat account: K2's member mirror (`k2:workspace:<id>`,
/// active), else whether a grant is waiting on Sew.
pub(crate) fn chat_account(project_id: &str) -> R<ChatAccount> {
    let ext = format!("k2:workspace:{}", project_id.to_ascii_lowercase());
    let member = k2_core::tool_hook::chat_member(&ext)
        .map_err(|e| ChatErr::new("chat_unavailable", 503, format!("can't read {PRODUCT_NAME}'s chat members ({e})")))?;
    if member.is_some_and(|m| m.state == k2_core::tool_hook::members::ACTIVE) {
        return Ok(ChatAccount::Active);
    }
    Ok(if has_chat_grant(project_id)? { ChatAccount::Pending } else { ChatAccount::None })
}

/// The refusal for an agent that needs its own chat account and has none
/// Sew knows: 403 `chat_account_needed` (the `chat.account` card's wall)
/// when it has no grant, 409 `chat_account_pending` while Sew sets one up.
pub(crate) fn no_chat_account(c: &Caller, what: &str) -> R<ChatErr> {
    Ok(if has_chat_grant(&c.project_id)? {
        ChatErr::new(
            "chat_account_pending",
            409,
            format!(
                "{}'s chat account is granted but Sew is still setting it up (a few seconds after the grant). Run \
                 this again in a few seconds; if it stays like this past a minute, tell your human ({CLI_NAME} hostchat status shows Sew's health)",
                c.handle
            ),
        )
    } else {
        ChatErr::new(
            CHAT_ACCOUNT_NEEDED,
            403,
            format!(
                "{h} has no chat account yet. {what}. Grant the agent chat access first (its own chat account): {how}. Then run this again",
                h = c.handle,
                how = account_how(c)
            ),
        )
        .with("workspace", c.handle.clone())
    })
}

/// How the agent gets its chat account: ask on a card (the refusal ends
/// with the line while permission cards are on for its workspace), or the
/// owner's grant.
fn account_how(c: &Caller) -> String {
    let grant = format!("{CLI_NAME} app grant add --kind chat --subject-kind workspace --subject {} --scope coworker", c.handle);
    if k2_core::permission::gate::enabled_for(&c.project_id) {
        format!("ask for it with the Ask with: line below (the owner allows it), or the owner runs {grant}")
    } else {
        format!("ask your human; the owner runs {grant}")
    }
}

/// How the agent gets "Manage chat and voice".
fn manage_how(c: &Caller) -> String {
    let set = format!("{CLI_NAME} agent access set {} chat_manage on", c.handle);
    if k2_core::permission::gate::enabled_for(&c.project_id) {
        format!("ask for it with the Ask with: line below (the owner or an admin allows it), or they run {set}")
    } else {
        format!("ask your human; the owner or an admin runs {set}")
    }
}

/// The refusal code for "this agent needs its own chat account first".
pub const CHAT_ACCOUNT_NEEDED: &str = "chat_account_needed";

/// The Space that governs a channel: its own, or the default Space for a
/// DM outside every Space.
fn governing_space(sew: &dyn SewChat, a: &ActAs, ch: &Channel) -> R<Option<String>> {
    match &ch.space_id {
        Some(s) => Ok(Some(s.clone())),
        None => Ok(sew.default_space(a).map_err(sew_err)?.map(|s| s.id)),
    }
}

/// The caller's access in the channel's Space (403 `not_granted` without).
pub(crate) fn access_for(c: &Caller, sew: &dyn SewChat, a: &ActAs, ch: &Channel) -> R<store::Access> {
    // Sew chat is for people: no DM with a box person, no K5 channel
    // without a grant (prd-home-people-channels-v1 §13).
    super::home_gate::check(c, a, ch)?;
    let space = governing_space(sew, a, ch)?;
    let row = match &space {
        Some(s) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            store::get_access(&conn, &c.project_id, s).map_err(internal)?
        }
        None => None,
    };
    row.ok_or_else(|| {
        ChatErr::new(
            "not_granted",
            403,
            format!(
                "you have no chat access in {} — ask your human ({CLI_NAME} chat access grant)",
                ch.space_slug.as_deref().unwrap_or("this Space")
            ),
        )
    })
}

// ── reads ────────────────────────────────────────────────────────────

fn access(c: &Caller) -> R<Value> {
    let rows = all_access(c)?;
    Ok(json!({
        "ok": true,
        "workspace": c.handle,
        "chatManage": k2_core::workspace::settings::agents_can_manage_chat(&c.project_id),
        "access": rows.iter().map(|a| json!({
            "space": a.space_slug, "spaceId": a.space_id, "level": a.level.as_str(), "approval": a.approval.as_str(),
        })).collect::<Vec<_>>(),
    }))
}

fn whoami(c: &Caller) -> R<Value> {
    let sew = backend()?;
    let rows = need_any_access(c)?;
    let me = sew.me(&c.act_as(None)).map_err(sew_err)?;
    let queued = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::queued_count(&conn, &c.project_id).map_err(internal)?
    };
    let assists = assistant_of(&c.project_id)?;
    Ok(json!({
        "ok": true,
        "workspace": c.handle,
        "memberId": me.member_id,
        "username": me.username,
        "assistantOf": assists.map(|p| p.username),
        "chatManage": k2_core::workspace::settings::agents_can_manage_chat(&c.project_id),
        "spaces": rows.iter().map(|a| json!({"space": a.space_slug, "level": a.level.as_str(), "approval": a.approval.as_str()})).collect::<Vec<_>>(),
        "queued": queued,
    }))
}

fn spaces(c: &Caller) -> R<Value> {
    let sew = backend()?;
    let rows = need_any_access(c)?;
    let seen = sew.spaces(&c.act_as(None)).map_err(sew_err)?;
    let out: Vec<Value> = seen
        .iter()
        .filter_map(|s| {
            rows.iter().find(|a| a.space_id == s.id).map(|a| {
                json!({"id": s.id, "space": s.slug, "name": s.name, "level": a.level.as_str(), "approval": a.approval.as_str()})
            })
        })
        .collect();
    Ok(json!({ "ok": true, "spaces": out }))
}

fn channel_json(ch: &Channel) -> Value {
    json!({
        "addr": sew::channel_addr(ch), "id": ch.id, "name": ch.name, "kind": ch.kind.as_str(),
        "private": ch.private, "archived": ch.archived, "canSend": ch.can_send,
    })
}

fn channels(c: &Caller, params: &HashMap<String, String>) -> R<Value> {
    let sew = backend()?;
    let rows = need_any_access(c)?;
    let a = c.act_as(None);
    let wanted: Vec<&store::Access> = match param(params, "space") {
        Some(slug) => {
            let r = rows.iter().find(|r| r.space_slug.eq_ignore_ascii_case(slug)).ok_or_else(|| {
                ChatErr::new("not_granted", 403, format!("you have no chat access in {slug} ({CLI_NAME} chat spaces lists yours)"))
            })?;
            vec![r]
        }
        None => rows.iter().collect(),
    };
    let mut out = Vec::new();
    for r in wanted {
        for ch in sew.channels(&a, Some(&r.space_id)).map_err(sew_err)? {
            if super::home_gate::visible(c, &a, &ch) {
                out.push(channel_json(&ch));
            }
        }
    }
    Ok(json!({ "ok": true, "channels": out }))
}

/// One message on the wire. Other people's bodies are untrusted content;
/// the CLI wraps them in UNTRUSTED markers (like mail).
pub(crate) fn message_json(m: &Message, ch: &Channel, me: &str) -> Value {
    let mut v = json!({
        "id": sew::wire_msg_id(&m.id),
        "addr": sew::channel_addr(ch),
        "author": {"id": m.author_id, "username": m.author_username, "kind": if m.author_is_agent { "agent" } else { "person" }},
        "body": if m.deleted { Value::Null } else { Value::String(m.body.clone()) },
        "createdAt": m.created_at,
        "edited": m.edited_at.is_some(),
        "deleted": m.deleted,
        "replyTo": m.reply_to.as_deref().map(sew::wire_msg_id),
        "replyCount": m.reply_count,
        "following": m.following,
        "mentionsMe": m.mentions_me,
        "mine": m.author_id == me,
        "reactions": m.reactions.iter().map(|r| json!({"emoji": r.emoji, "count": r.count, "me": r.me})).collect::<Vec<_>>(),
        "reference": m.reference.as_ref().map(|r| json!({"id": sew::wire_msg_id(&r.message_id), "kind": r.kind})),
    });
    if let Some(o) = &m.on_behalf_of {
        v["onBehalfOf"] = o.clone().into();
        // K2's metadata for a post an assistant made on someone's behalf
        // (Rosson 2026-10-27): whether that person has reviewed it yet.
        // Sew doesn't carry it; a K2 read joins it from K2's record.
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Ok(Some(b)) = store::get_behalf(&conn, &m.id) {
            v["onBehalfReview"] = behalf_json(&b);
        }
    }
    // KM1-ready: only echoed when Sew sent them (never required).
    if let Some(k) = &m.message_kind {
        v["kind"] = k.clone().into();
    }
    if let Some(w) = m.wake {
        v["wake"] = w.into();
    }
    if let Some(r) = &m.response {
        v["response"] = r.clone();
    }
    v
}

/// `<space>/<channel>` → the channel, resolved by Sew AS the agent.
pub(crate) fn resolve_channel(sew: &dyn SewChat, a: &ActAs, raw: &str) -> R<Channel> {
    resolve_addr(sew, a, raw)
}

fn resolve_addr(sew: &dyn SewChat, a: &ActAs, raw: &str) -> R<Channel> {
    let addr = Addr::parse(raw).map_err(usage)?;
    sew.resolve(a, &addr.space, &addr.channel).map_err(sew_err)
}

fn messages(c: &Caller, params: &HashMap<String, String>) -> R<Value> {
    let sew = backend()?;
    need_any_access(c)?;
    let raw = param(params, "in").or_else(|| param(params, "addr")).ok_or_else(|| usage("name a channel: in=<space>/<channel>"))?;
    let limit: u32 = match param(params, "limit") {
        Some(l) => l.parse().ok().filter(|n| (1..=100).contains(n)).ok_or_else(|| usage("limit is 1–100"))?,
        None => 20,
    };
    let before = match param(params, "before") {
        Some(b) => Some(sew::sew_msg_id(b).ok_or_else(|| usage("before takes a msg_… id"))?),
        None => None,
    };
    let a = c.act_as(None);
    let ch = resolve_addr(sew.as_ref(), &a, raw)?;
    access_for(c, sew.as_ref(), &a, &ch)?; // read is the floor: any row reads
    let me = sew.me(&a).map_err(sew_err)?;
    let page = sew.messages(&a, &ch.id, limit, before.as_deref()).map_err(sew_err)?;
    let next = page.messages.first().filter(|_| page.has_more).map(|m| sew::wire_msg_id(&m.id));
    Ok(json!({
        "ok": true,
        "addr": sew::channel_addr(&ch),
        "messages": page.messages.iter().map(|m| message_json(m, &ch, &me.member_id)).collect::<Vec<_>>(),
        "hasMore": page.has_more,
        "nextBefore": next,
    }))
}

fn read(c: &Caller, params: &HashMap<String, String>) -> R<Value> {
    let sew = backend()?;
    need_any_access(c)?;
    let id = param(params, "id").and_then(sew::sew_msg_id).ok_or_else(|| usage("name a message: id=msg_…"))?;
    let a = c.act_as(None);
    let m = sew.message(&a, &id).map_err(sew_err)?;
    let ch = sew.channel(&a, &m.channel_id).map_err(sew_err)?;
    access_for(c, sew.as_ref(), &a, &ch)?;
    let me = sew.me(&a).map_err(sew_err)?;
    Ok(json!({ "ok": true, "message": message_json(&m, &ch, &me.member_id) }))
}

// ── wait ─────────────────────────────────────────────────────────────

static WAITS: Mutex<Option<HashMap<String, usize>>> = Mutex::new(None);

/// One of the workspace's [`core::WAITS_PER_WORKSPACE`] wait slots.
struct WaitSlot(String);

impl WaitSlot {
    fn take(project_id: &str) -> R<Self> {
        let mut g = WAITS.lock().expect("wait slots");
        let m = g.get_or_insert_with(HashMap::new);
        let n = m.entry(project_id.to_string()).or_insert(0);
        if *n >= core::WAITS_PER_WORKSPACE {
            return Err(ChatErr::new(
                "rate_limited",
                429,
                format!("at most {} waits at once per workspace", core::WAITS_PER_WORKSPACE),
            ));
        }
        *n += 1;
        Ok(WaitSlot(project_id.to_string()))
    }
}

impl Drop for WaitSlot {
    fn drop(&mut self) {
        if let Some(m) = WAITS.lock().expect("wait slots").as_mut() {
            if let Some(n) = m.get_mut(&self.0) {
                *n = n.saturating_sub(1);
            }
        }
    }
}

/// `wait [--in <space>/<channel>] [--mention] [--outbox [out_…]]`: returns
/// on the FIRST match; `timedOut: true` (CLI exit 2) at the deadline.
fn wait(c: &Caller, params: &HashMap<String, String>) -> R<Value> {
    let timeout = core::parse_timeout(param(params, "timeout")).map_err(usage)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
    if let Some(o) = params.get("outbox") {
        let _slot = WaitSlot::take(&c.project_id)?;
        return wait_outbox(c, Some(o.trim()).filter(|s| !s.is_empty() && *s != "any"), deadline);
    }
    let mention = matches!(param(params, "mention"), Some("1" | "true" | "yes"));
    let Some(raw) = param(params, "in") else {
        return wait_hub(c, mention, deadline);
    };
    let sew = backend()?;
    need_any_access(c)?;
    let a = c.act_as(None);
    let ch = resolve_addr(sew.as_ref(), &a, raw)?;
    super::home_gate::refuse_notifications(&ch)?;
    access_for(c, sew.as_ref(), &a, &ch)?;
    let me = sew.me(&a).map_err(sew_err)?;
    let _slot = WaitSlot::take(&c.project_id)?;
    // Cursor: the newest message now (so only NEW messages return).
    let mut cursor = sew.messages(&a, &ch.id, 1, None).map_err(sew_err)?.messages.last().map(|m| m.id.clone());
    if let Some(after) = param(params, "after") {
        cursor = Some(sew::sew_msg_id(after).ok_or_else(|| usage("after takes a msg_… id"))?);
    }
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() {
            return Ok(json!({ "ok": true, "timedOut": true, "nextAfter": cursor.as_deref().map(sew::wire_msg_id) }));
        }
        let wait_ms = (left.as_millis() as u64).min(core::SEW_WAIT_MS_MAX);
        let got = sew.wait(&a, &ch.id, cursor.as_deref(), wait_ms).map_err(sew_err)?;
        if let Some(last) = got.last() {
            cursor = Some(last.id.clone());
        }
        let hits: Vec<&Message> = got.iter().filter(|m| m.author_id != me.member_id && (!mention || m.mentions_me)).collect();
        if !hits.is_empty() {
            return Ok(json!({
                "ok": true,
                "timedOut": false,
                "messages": hits.iter().map(|m| message_json(m, &ch, &me.member_id)).collect::<Vec<_>>(),
                "nextAfter": cursor.as_deref().map(sew::wire_msg_id),
            }));
        }
        if got.is_empty() {
            // A Sew long-poll that returned early with nothing: don't spin.
            std::thread::sleep(std::time::Duration::from_millis(wait_ms.min(250)));
        }
    }
}

/// `wait` without an address (S31): the agent's next delivery from the hub
/// — a mention, a DM, a followed channel or thread (`mention`: mentions and
/// DMs only). Never delayed by prefs; what it returns is not also typed
/// into the terminal.
fn wait_hub(c: &Caller, mention: bool, deadline: std::time::Instant) -> R<Value> {
    backend()?;
    need_any_access(c)?;
    if !super::hub::is_running(&c.project_id) {
        return Err(ChatErr::new(
            "hub_not_running",
            503,
            "your chat deliveries aren't running yet (they start within 30 s of chat being on and your access); \
             retry, or wait on one channel with --in <space>/<channel>",
        ));
    }
    let _slot = WaitSlot::take(&c.project_id)?;
    let ticket = super::hub::register_waiter(&c.project_id, mention);
    let left = deadline.saturating_duration_since(std::time::Instant::now());
    match ticket.rx.recv_timeout(left) {
        Ok(ds) => Ok(json!({
            "ok": true,
            "timedOut": false,
            "messages": ds.iter().map(super::hub::delivery_json).collect::<Vec<_>>(),
        })),
        Err(_) => Ok(json!({ "ok": true, "timedOut": true })),
    }
}

fn wait_outbox(c: &Caller, id: Option<&str>, deadline: std::time::Instant) -> R<Value> {
    // Which item(s): one, or any of the caller's queued ones right now.
    let watched: Vec<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        expire_now(&conn)?;
        match id {
            Some(id) => {
                let row = store::outbox(&conn, id).map_err(internal)?.filter(|r| r.project_id == c.project_id);
                vec![row.ok_or_else(|| ChatErr::new("not_found", 404, format!("no queued post '{id}'")))?.id]
            }
            None => store::outbox_for(&conn, &c.project_id, 500)
                .map_err(internal)?
                .into_iter()
                .filter(|r| r.status == "queued")
                .map(|r| r.id)
                .collect(),
        }
    };
    if watched.is_empty() {
        return Err(ChatErr::new("not_found", 404, "you have no queued posts to wait for"));
    }
    loop {
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            expire_now(&conn)?;
            for id in &watched {
                if let Some(r) = store::outbox(&conn, id).map_err(internal)? {
                    if r.status != "queued" {
                        return Ok(json!({ "ok": true, "timedOut": false, "item": outbox_json(&r) }));
                    }
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return Ok(json!({ "ok": true, "timedOut": true, "watching": watched }));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

// ── outbox ───────────────────────────────────────────────────────────

/// An outbox item as its agent sees it (no body; the body is cleared on
/// every decision anyway).
pub(crate) fn outbox_json(r: &store::OutboxRow) -> Value {
    json!({
        "id": r.id,
        "action": r.action,
        "addr": r.addr,
        "status": r.status,
        "onBehalfOf": r.on_behalf_of,
        "queueReason": r.queue_reason,
        "bodyBytes": r.body_bytes,
        "createdAt": r.created_at,
        "expiresAt": r.expires_at,
        "decidedAt": r.decided_at,
        "decidedBy": r.decided_by,
        "decidedKind": r.decided_kind,
        "confirmMethod": r.confirm_method,
        "note": r.note,
        "delivery": r.delivery,
        "messageId": r.message_id.as_deref().map(sew::wire_msg_id),
        "sewCode": r.sew_code,
    })
}

fn outbox(c: &Caller, params: &HashMap<String, String>) -> R<Value> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    expire_now(&conn)?;
    if let Some(id) = param(params, "id") {
        // Another workspace's id is the same 404 as an unknown one.
        let r = store::outbox(&conn, id)
            .map_err(internal)?
            .filter(|r| r.project_id == c.project_id)
            .ok_or_else(|| ChatErr::new("not_found", 404, format!("no queued post '{id}'")))?;
        return Ok(json!({ "ok": true, "items": [outbox_json(&r)] }));
    }
    let limit: i64 = param(params, "limit").and_then(|l| l.parse().ok()).filter(|n| (1..=200).contains(n)).unwrap_or(50);
    let rows = store::outbox_for(&conn, &c.project_id, limit).map_err(internal)?;
    Ok(json!({ "ok": true, "items": rows.iter().map(outbox_json).collect::<Vec<_>>() }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct IdBody {
    id: String,
}

fn outbox_cancel(c: &Caller, body: &[u8]) -> R<Value> {
    let b: IdBody = parse_body(body)?;
    let id = b.id.trim();
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        expire_now(&conn)?;
        let r = store::outbox(&conn, id)
            .map_err(internal)?
            .filter(|r| r.project_id == c.project_id)
            .ok_or_else(|| ChatErr::new("not_found", 404, format!("no queued post '{id}'")))?;
        let by = format!("agent:{}", c.handle);
        let d = store::Decision {
            status: store::OutboxStatus::Cancelled,
            by: &by,
            kind: store::DecidedKind::System,
            method: None,
            note: Some("cancelled by the agent"),
        };
        store::decide(&conn, &r.id, &d, now()).map_err(|e| match e {
            store::DecideErr::NotQueued(s) => ChatErr::new("not_queued", 409, format!("{id} is already {s}; only a queued post can be cancelled")),
            store::DecideErr::NotFound => ChatErr::new("not_found", 404, format!("no queued post '{id}'")),
            store::DecideErr::Db(e) => internal(e),
        })?
    };
    emit_hook(
        k2_core::agent_hooks::HookEvent::SewChatApprovalDecided,
        json!({"outboxId": row.id, "status": row.status, "decidedKind": row.decided_kind}),
    );
    Ok(json!({ "ok": true, "id": row.id, "status": row.status }))
}

// ── writes ───────────────────────────────────────────────────────────

/// One write body. Identity fields (`from`, `project`, `workspace`,
/// `agent`) are unknown fields → 400.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct WriteBody {
    /// send: `<space>/<channel>`; reply: `msg_…`; dm: a K2 username.
    #[serde(default)]
    to: Option<String>,
    /// edit/delete: the `msg_…`.
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    key: Option<String>,
    /// `--for <user>`: the person an assistant speaks for. The post is
    /// still the agent's own (Rosson 2026-10-27).
    #[serde(default)]
    on_behalf_of: Option<String>,
    #[serde(default)]
    broadcast: bool,
    /// KM1, optional (`text` / true / absent are the only values until
    /// Sew KM1 is on the pinned tag).
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    wake: Option<bool>,
    #[serde(default)]
    respond_to: Option<String>,
    /// KM1 `--parts`: reserved like `kind`.
    #[serde(default)]
    parts: Option<Value>,
}

/// The resolved target of a write.
struct Target {
    channel: Channel,
    /// reply: the thread root; edit/delete: the message.
    target_id: Option<String>,
    /// edit/delete: the message being changed.
    message: Option<Message>,
    root: Option<Message>,
}

fn write_route(c: &Caller, action: Action, body: &[u8]) -> R<Value> {
    let b: WriteBody = parse_body(body)?;
    // 1. Parse and validate (before any Sew call or row).
    let to = match action {
        Action::Send | Action::Reply | Action::Dm => {
            b.to.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| usage("name where to post: to"))?.to_string()
        }
        Action::Edit | Action::Delete => {
            b.id.as_deref().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| usage("name the message: id=msg_…"))?.to_string()
        }
    };
    let text = if action.is_content() {
        let t = b.text.clone().ok_or_else(|| usage("text is required"))?;
        core::check_body(&t).map_err(|e| match e {
            core::BodyError::Empty => usage("text is empty"),
            core::BodyError::TooLarge => ChatErr::new("too_large", 413, format!("a message is at most {} bytes", core::BODY_MAX)),
        })?;
        Some(t)
    } else {
        if b.text.is_some() {
            return Err(usage("delete takes no text"));
        }
        None
    };
    if b.broadcast && action != Action::Reply {
        return Err(usage("--broadcast is for reply"));
    }
    if b.kind.as_deref().is_some_and(|k| k != "text") || b.wake == Some(false) || b.respond_to.is_some() || b.parts.is_some() {
        return Err(ChatErr::new(
            "needs_km1",
            422,
            "--kind, --parts, --no-wake and --respond-to need Sew KM1, which this box doesn't have yet",
        ));
    }
    let key = match b.key.as_deref() {
        Some(k) => {
            core::check_key(k).map_err(usage)?;
            k.to_string()
        }
        None => core::generated_key(),
    };
    let as_given = b.on_behalf_of.as_deref().map(str::trim).filter(|u| !u.trim_start_matches('@').is_empty());
    let sha = text.as_deref().map(core::body_sha256);
    let target_word = match action {
        Action::Dm => format!("@{}", to.trim_start_matches('@')),
        _ => to.clone(),
    };

    // 1b. Sew chat is for people: an agent with no K5 grant never sends into
    // the K5 Space, and nothing reaches Sew first.
    if action == Action::Send {
        super::home_gate::refuse_k5_send(c, &to)?;
    }

    // 2. Sew on; the caller has chat somewhere.
    let sew = backend()?;
    need_any_access(c)?;

    // 2b. Whom the agent speaks for. Sew stamps every post of an assistant
    // as on behalf of its person, so `--for` must name exactly that person,
    // a coworker can't use it, and an assistant must say it. The post stays
    // the agent's own; it never waits for that person (Rosson 2026-10-27).
    let on_behalf: Option<Person> = match (as_given, assistant_of(&c.project_id)?) {
        (Some(given), Some(p)) if person::names(&p, given) => Some(p),
        (Some(_), Some(p)) => {
            return Err(ChatErr::new(
                "not_assistant",
                403,
                format!("you assist @{} in chat; --for can only name them", p.username),
            ))
        }
        (Some(_), None) => {
            return Err(ChatErr::new(
                "not_assistant",
                403,
                "this workspace is a coworker in chat, not someone's assistant: post without --for",
            ))
        }
        (None, Some(p)) if action.is_content() => {
            return Err(ChatErr::new(
                "on_behalf_required",
                400,
                format!(
                    "you are @{0}'s assistant in chat, so everything you write shows as on behalf of @{0} — say so with --for {0}",
                    p.username
                ),
            ))
        }
        (None, _) => None,
    };
    let on_behalf_name = on_behalf.as_ref().map(|p| p.username.clone());

    // 3. Key replay: the same live attempt returns its first result.
    let now0 = now();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        expire_now(&conn)?;
        if let Some(prev) = store::live_action_by_key(&conn, &c.project_id, &key).map_err(internal)? {
            if prev.action == action.as_str() && prev.addr == target_word && prev.body_sha256 == sha {
                return replay(&conn, &prev, &key);
            }
            return Err(ChatErr::new(
                "idempotency_conflict",
                409,
                format!("key '{key}' was already used for a different message; pick a new --key"),
            ));
        }
        // 4. K2's own limits (counted over every attempt; restart-proof).
        rate_limit(&conn, &c.project_id, action, now0)?;
    }

    // 5. Sew resolves the target AS the agent (masked 404 first).
    let a = c.act_as(on_behalf_name.clone());
    let me = sew.me(&a).map_err(sew_err)?;
    let t = resolve_target(sew.as_ref(), &a, action, &to)?;

    // 6. The Space's access row and the level.
    let acc = access_for(c, sew.as_ref(), &a, &t.channel)?;
    let base = store::ActionRow {
        id: core::new_id("act_"),
        project_id: c.project_id.clone(),
        k2_session: c.session_id.clone(),
        action: action.as_str().into(),
        space_id: Some(acc.space_id.clone()),
        channel_id: Some(t.channel.id.clone()),
        target_id: t.target_id.clone(),
        addr: target_word.clone(),
        on_behalf_of: on_behalf_name.clone(),
        level: Some(acc.level.as_str().into()),
        approval: Some(acc.approval.as_str().into()),
        addressed: Some(is_addressed(&t, &me.member_id)),
        status: "refused".into(),
        client_key: key.clone(),
        body_sha256: sha.clone(),
        body_bytes: text.as_ref().map(|t| t.len() as i64),
        created_at: now0,
        updated_at: now0,
        ..Default::default()
    };
    let mut moderating = false;
    if let Some(m) = &t.message {
        if m.author_id != me.member_id {
            // Deleting someone else's message is moderation (K20): Manage
            // Sew on the workspace AND level manage in the Space; Sew then
            // checks MANAGE_MESSAGES. Editing someone else's never is.
            let may_moderate = action == Action::Delete
                && acc.level == Level::Manage
                && k2_core::workspace::settings::agents_can_manage_chat(&c.project_id);
            if !may_moderate {
                refuse(&base, "not_author")?;
                let hint = if action == Action::Delete {
                    "you can only delete your own messages — removing someone else's is moderation: it needs the Manage \
                     chat and voice switch and level manage in this Space"
                } else {
                    "you can only edit your own messages"
                };
                return Err(ChatErr::new("not_author", 403, hint));
            }
            moderating = true;
        }
    }
    let need = if moderating {
        Level::Manage
    } else {
        core::level_needed(action, t.message.as_ref().is_some_and(|m| m.reply_to.is_some()))
    };
    if acc.level < need {
        refuse(&base, "level_denied")?;
        return Err(level_denied(acc.level, need, action, &acc.space_slug));
    }

    // 7. Queue (content writes only) when the Space's mode says so. A post
    // that speaks for a person never queues for that person: it carries an
    // after-the-fact review instead (Rosson 2026-10-27, ticket 411eda53).
    if action.is_content() && acc.approval == ApprovalMode::Required {
        let q = Queued { reason: "approval_required", person: on_behalf.clone() };
        return enqueue(c, base, &t, text.expect("content write has text"), b.broadcast, &key, b.kind, b.wake, now0, q);
    }

    // 8. No row, no send (an on-behalf write's review row goes in with it).
    let row = store::ActionRow { status: "sending".into(), ..base };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        store::insert_action(&conn, &row).map_err(|e| internal(format!("{e} (nothing was sent)")))?;
        if action.is_content() {
            if let Some(p) = &on_behalf {
                store::insert_behalf(&conn, &behalf_row(&row, p, None, now0))
                    .map_err(|e| internal(format!("{e} (nothing was sent)")))?;
            }
        }
    }
    let idem = format!("k2c-{key}");
    let res = match action {
        Action::Send | Action::Reply | Action::Dm => sew
            .create(
                &a,
                &NewMessage {
                    channel_id: t.channel.id.clone(),
                    body: text.clone().unwrap_or_default(),
                    reply_to: t.target_id.clone().filter(|_| action == Action::Reply),
                    broadcast: b.broadcast,
                    idempotency_key: idem.clone(),
                },
            )
            .map(|m| Some(m.id)),
        Action::Edit => sew.edit(&a, t.target_id.as_deref().unwrap_or(""), text.as_deref().unwrap_or(""), &idem).map(|m| Some(m.id)),
        Action::Delete => sew.delete(&a, t.target_id.as_deref().unwrap_or(""), &idem).map(|_| t.target_id.clone()),
    };
    let db = k2_core::db::shared();
    let conn = db.lock();
    match res {
        Ok(mid) => {
            store::finish_action(&conn, &row.id, "posted", mid.as_deref(), None, None, now()).map_err(internal)?;
            let mut v = json!({
                "ok": true,
                "id": mid.as_deref().map(sew::wire_msg_id),
                "status": if action == Action::Delete { "deleted" } else { "posted" },
                "key": key,
                "addr": sew::channel_addr(&t.channel),
            });
            if let Some(bh) = store::get_behalf(&conn, &row.id).map_err(internal)? {
                v["onBehalf"] = behalf_json(&bh);
            }
            Ok(v)
        }
        Err(e) => {
            store::finish_action(&conn, &row.id, "failed", None, Some(&e.code), Some(i64::from(e.status)), now()).map_err(internal)?;
            let mut err = sew_err(e);
            if err.status >= 500 {
                err = err.with("key", key.clone());
                err.hint = format!("{} (re-run with --key {key} to retry without a double post)", err.hint);
            }
            Err(err)
        }
    }
}

fn resolve_target(sew: &dyn SewChat, a: &ActAs, action: Action, to: &str) -> R<Target> {
    match action {
        Action::Send => {
            let channel = resolve_addr(sew, a, to)?;
            Ok(Target { channel, target_id: None, message: None, root: None })
        }
        Action::Dm => {
            let user = to.trim_start_matches('@');
            if user.is_empty() || user.contains('/') {
                return Err(usage(concat!("dm takes a ", product_name!(), " username: dm <user> \"text\"")));
            }
            // HP-31: never open (find-or-create) a DM with a box person.
            super::home_gate::check_dm_target(sew, a, user)?;
            let channel = sew.open_dm(a, user).map_err(sew_err)?;
            Ok(Target { channel, target_id: None, message: None, root: None })
        }
        Action::Reply => {
            let id = sew::sew_msg_id(to).ok_or_else(|| usage("reply takes a msg_… id"))?;
            let m = sew.message(a, &id).map_err(sew_err)?;
            // Replying to a reply answers in the same thread.
            let root = match &m.reply_to {
                Some(r) => sew.message(a, r).map_err(sew_err)?,
                None => m,
            };
            let channel = sew.channel(a, &root.channel_id).map_err(sew_err)?;
            Ok(Target { channel, target_id: Some(root.id.clone()), message: None, root: Some(root) })
        }
        Action::Edit | Action::Delete => {
            let id = sew::sew_msg_id(to).ok_or_else(|| usage("name the message: id=msg_…"))?;
            let m = sew.message(a, &id).map_err(sew_err)?;
            let channel = sew.channel(a, &m.channel_id).map_err(sew_err)?;
            Ok(Target { channel, target_id: Some(m.id.clone()), message: Some(m), root: None })
        }
    }
}

/// The addressed rules (A1–A4) for the audit row.
fn is_addressed(t: &Target, me: &str) -> bool {
    let f = core::AddressFacts {
        dm_member: t.channel.kind.is_dm() && t.channel.dm_member_ids.iter().any(|m| m == me),
        root_mentions_me: t.root.as_ref().is_some_and(|r| r.mentions_me),
        following: t.root.as_ref().is_some_and(|r| r.following),
        root_author_is_me: t.root.as_ref().is_some_and(|r| r.author_id == me),
        recent_reply_mentions_me: false,
    };
    core::addressed(&f).is_some()
}

fn refuse(base: &store::ActionRow, reason: &str) -> R<()> {
    let row = store::ActionRow { status: "refused".into(), reason: Some(reason.into()), ..base.clone() };
    let db = k2_core::db::shared();
    let conn = db.lock();
    store::insert_action(&conn, &row).map_err(internal)
}

fn level_denied(have: Level, need: Level, action: Action, space: &str) -> ChatErr {
    let hint = match (have, action) {
        (Level::Read, _) => format!("your chat level in {space} is 'read': you can read but not write — ask your human for 'reply' or 'send'"),
        (Level::Reply, Action::Send) => format!(
            "your chat level in {space} is 'reply': answer under a message ({CLI_NAME} chat reply msg_… \"…\") — or ask your human for 'send'"
        ),
        (Level::Reply, Action::Dm) => format!("your chat level in {space} is 'reply': starting a DM needs 'send' — ask your human"),
        _ => format!("your chat level in {space} is '{}'; this needs '{}' — ask your human", have.as_str(), need.as_str()),
    };
    ChatErr::new("level_denied", 403, hint).with("level", have.as_str()).with("needs", need.as_str())
}

fn rate_limit(conn: &rusqlite::Connection, project_id: &str, action: Action, now: i64) -> R<()> {
    let windows: &[(i64, i64)] = if action.is_content() {
        &[(60, core::CONTENT_PER_MIN), (3600, core::CONTENT_PER_HOUR)]
    } else {
        &[(60, core::LIGHT_PER_MIN)]
    };
    for (secs, cap) in windows {
        let (n, oldest) = store::count_since(conn, project_id, action.is_content(), now - secs).map_err(|e| {
            ChatErr::new("unavailable", 503, format!("can't read the chat rate counter ({e}); nothing was sent"))
        })?;
        if n >= *cap {
            let retry = oldest.map(|o| (o + secs - now).max(1)).unwrap_or(*secs);
            return Err(ChatErr::new("rate_limited", 429, format!("at most {cap} of these per {secs} s; retry in {retry} s"))
                .with("retryAfter", retry)
                .with("window", *secs));
        }
    }
    Ok(())
}

fn replay(conn: &rusqlite::Connection, prev: &store::ActionRow, key: &str) -> R<Value> {
    match prev.outbox_id.as_deref() {
        Some(out) => {
            let r = store::outbox(conn, out).map_err(internal)?.ok_or_else(|| internal("replayed item is gone"))?;
            Ok(json!({ "ok": true, "id": r.id, "status": "queued", "outboxStatus": r.status, "key": key, "replayed": true }))
        }
        None => Ok(json!({
            "ok": true,
            "id": prev.message_id.as_deref().map(sew::wire_msg_id),
            "status": if prev.status == "sending" { "sending" } else if prev.action == "delete" { "deleted" } else { "posted" },
            "key": key,
            "replayed": true,
        })),
    }
}

/// Why a write queues, and the person it speaks for.
struct Queued {
    reason: &'static str,
    /// The person an assistant's queued post speaks for (it still never
    /// waits for them: they review it after it posts).
    person: Option<Person>,
}

/// The review row of an on-behalf write (`pending`).
pub(crate) fn behalf_row(row: &store::ActionRow, p: &Person, outbox_id: Option<String>, now0: i64) -> store::Behalf {
    store::Behalf {
        action_id: row.id.clone(),
        person: p.external_id.clone(),
        person_name: p.username.clone(),
        project_id: row.project_id.clone(),
        action: row.action.clone(),
        outbox_id,
        state: "pending".into(),
        created_at: now0,
        ..Default::default()
    }
}

/// The on-behalf metadata a post carries (Rosson 2026-10-27): the person,
/// and whether they have reviewed it yet (who and when). UIs may use it or
/// ignore it.
pub(crate) fn behalf_json(b: &store::Behalf) -> Value {
    json!({
        "onBehalfOf": b.person_name,
        "person": b.person,
        "state": b.state,
        "decidedBy": b.decided_by,
        "decidedKind": b.decided_kind,
        "decidedAt": b.decided_at,
        "confirmMethod": b.confirm_method,
        "note": b.note,
        "write": b.action_id,
    })
}

#[allow(clippy::too_many_arguments)]
fn enqueue(
    c: &Caller,
    base: store::ActionRow,
    t: &Target,
    text: String,
    broadcast: bool,
    key: &str,
    kind: Option<String>,
    wake: Option<bool>,
    now0: i64,
    q: Queued,
) -> R<Value> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let n = store::queued_count(&conn, &c.project_id).map_err(internal)?;
    if n >= core::QUEUE_CAP {
        drop(conn);
        refuse(&base, "queue_full")?;
        return Err(ChatErr::new(
            "queue_full",
            429,
            format!("{n} posts already wait for approval — wait for your human ({CLI_NAME} chat outbox)"),
        ));
    }
    let out_id = core::new_id("out_");
    let action_row = store::ActionRow { status: "queued".into(), outbox_id: Some(out_id.clone()), ..base.clone() };
    let o = store::OutboxRow {
        id: out_id.clone(),
        action_id: base.id.clone(),
        project_id: c.project_id.clone(),
        k2_session: c.session_id.clone(),
        agent_name: c.handle.clone(),
        action: base.action.clone(),
        space_id: base.space_id.clone(),
        channel_id: t.channel.id.clone(),
        target_id: t.target_id.clone(),
        addr: sew::channel_addr(&t.channel),
        on_behalf_of: base.on_behalf_of.clone(),
        on_behalf_person: q.person.as_ref().map(|p| p.external_id.clone()),
        broadcast,
        client_key: key.to_string(),
        body_sha256: core::body_sha256(&text),
        body_bytes: text.len() as i64,
        body: Some(text),
        message_kind: kind,
        wake,
        response: None,
        status: "queued".into(),
        queue_reason: q.reason.to_string(),
        created_at: now0,
        expires_at: store::expires_at(now0),
        ..Default::default()
    };
    store::queue(&conn, &action_row, &o).map_err(|e| internal(format!("{e} (nothing was queued)")))?;
    if let Some(p) = &q.person {
        // Reviewed by its person after it posts; dropped if it never does.
        store::insert_behalf(&conn, &behalf_row(&action_row, p, Some(out_id.clone()), now0)).map_err(internal)?;
    }
    drop(conn);
    // The notice never carries the body, the channel or the person.
    emit_hook(
        k2_core::agent_hooks::HookEvent::SewChatApprovalRequested,
        json!({"outboxId": out_id, "projectId": c.project_id, "agentName": c.handle}),
    );
    crate::push_routes::notify_chat_approval_requested(&c.handle, &out_id, &approver_usernames());
    Ok(json!({
        "ok": true,
        "id": out_id,
        "status": "queued",
        "queueReason": q.reason,
        "key": key,
        "expiresAt": o.expires_at,
        "hint": format!(
            "queued for approval ({out_id}): this Space holds posts for approval — track it with {CLI_NAME} chat outbox {out_id}, \
             or {CLI_NAME} chat wait --outbox {out_id}"
        ),
    }))
}

/// Who gets the approval push: the owner and admin logins (the people who
/// may approve; agents learn through hooks and `k2 hostchat approvals`).
fn approver_usernames() -> Vec<String> {
    let mut v = vec![k2_core::notify_prefs::OWNER.to_string()];
    if let Ok(users) = k2_core::connect_users::list_users() {
        v.extend(
            users
                .into_iter()
                .filter(|u| !u.disabled && u.role >= k2_core::connect_users::Role::Admin)
                .map(|u| u.username),
        );
    }
    v
}
