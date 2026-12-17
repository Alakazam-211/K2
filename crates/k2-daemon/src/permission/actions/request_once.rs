//! `request.once ref=<rq_…> hash=<sha256>` (0.47.1):
//! the generic card. When an agent is refused (401/403) and nothing more
//! specific maps the refusal (`permission::generic`), K2 keeps the exact
//! request for 15 minutes and the refusal teaches this card.
//!
//! - **What the card says:** the exact method, path, query and body, all of
//!   them (a request too long to show gets no card: [`SHOWN_MAX_CHARS`]), a
//!   plain line for the route's family (`generic::describe`) and the
//!   request's sha256. K2's words only; the agent's `--why` sits beside them.
//! - **Who answers:** the route's own login floor (`generic::approver_floor`):
//!   an Owner route (or one no login may use) asks the owner, every other
//!   route an Owner or an Admin. Admin tier: the agent's "Can ask for
//!   permission cards" switch, like every catalog card; the answer record
//!   says `tier: admin`. An agent never answers it (`refuse_self_approval`).
//! - **On Allow:** the server runs that exact request ONCE, as the person
//!   who clicked: the owner token, or a one-off session of their own login
//!   (so the route's own gates run as them), over this daemon's loopback
//!   port. Before it runs, the kept request is hashed again and must match
//!   the card's `hash` (a changed body is refused), it must not have run
//!   (a replay is refused) and it must be within its 15 minutes (a late
//!   Allow is refused). The answer goes on the card and to the agent with
//!   secrets taken out ([`scrub`]).
//! - **Kept in memory only:** a restart forgets the requests, and their
//!   cards go stale ("run your command again").

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard};

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamKind, ParamSpec, Proof, SettingsRef, Undo,
    WallCoverage, Words,
};
use k2_core::permission::request::PermissionRequest;
use k2_core::product_name;
use serde_json::{json, Value};

use super::held::text_param;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::cli_response::CliResponse;
use crate::permission::walls::Refused;

pub(crate) const ACTION: &str = "request.once";

/// How long the exact request is kept, and the card's whole life.
pub(crate) const TTL_SECS: i64 = 15 * 60;
/// The longest request a card shows (its query and body as text). The card
/// shows all of what it runs, so a longer one gets no card.
pub(crate) const SHOWN_MAX_CHARS: usize = 4000;
/// Requests kept at once; the oldest goes first.
const MAX_KEPT: usize = 512;
/// The answer's length on the card and in the agent's turn.
const ANSWER_MAX_CHARS: usize = 3000;

pub(crate) static SPEC: ActionSpec = ActionSpec {
    id: ACTION,
    area: Area::Misc,
    params: &[
        ParamSpec { key: "ref", kind: ParamKind::Text, required: true, list: false, choices: &[] },
        ParamSpec { key: "hash", kind: ParamKind::Text, required: true, list: false, choices: &[] },
    ],
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry { default_secs: TTL_SECS, max_secs: TTL_SECS },
    words: Words {
        setting: "Run one refused request",
        what_changes: "Let {ws} run {method} {route} once, as you: {what}",
        consequences: concat!(
            "{asks_owner}",
            product_name!(),
            " runs exactly this request once, as the person who allows it: {method} {route}, {detail}. Its sha256 is {short}. ",
            "A changed request, a second run or an Allow after 15 minutes is refused. {ws} is told the answer, with secrets taken out."
        ),
        scope: "{method} {route}",
        duration: "once",
        retry: "Read the answer in this turn; run your command again for anything more.",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "permission-cards", path: "Settings → Access → Permission Cards" },
    walls: &[],
    coverage: WallCoverage::None,
    form: None,
    machine_hints: &[],
};

// ── the kept requests ───────────────────────────────────────────────

/// One exact request, kept for its card.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Kept {
    /// `rq_…`: the card's `ref=`.
    pub id: String,
    pub workspace_id: String,
    pub method: String,
    pub path: String,
    /// Query and form values, the stamp and token keys left out.
    pub query: BTreeMap<String, String>,
    pub body: Option<Value>,
    /// sha256 over method, path, query and body ([`content_hash`]).
    pub hash: String,
    pub floor: Floor,
    pub expires_at: i64,
    pub ran: bool,
}

static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

fn kept() -> MutexGuard<'static, Vec<Kept>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

fn now() -> i64 {
    k2_core::overlay::now_secs()
}

/// Percent-encode a query key or value (RFC 3986 unreserved kept).
fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn query_string(query: &BTreeMap<String, String>) -> String {
    query.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&")
}

/// The binding: sha256 of the method, path, query and body, one per line.
pub(crate) fn content_hash(method: &str, path: &str, query: &BTreeMap<String, String>, body: Option<&Value>) -> String {
    let body = body.map(Value::to_string).unwrap_or_default();
    let text = format!("{}\n{path}\n{}\n{body}", method.to_ascii_uppercase(), query_string(query));
    k2_core::card_answers::sha256_hex(text.as_bytes())
}

impl Kept {
    fn hash_now(&self) -> String {
        content_hash(&self.method, &self.path, &self.query, self.body.as_ref())
    }
}

/// Keep `req` for a card (the refusal teaches its `ref` and `hash`). The
/// same open request from the same workspace keeps its first `ref`.
pub(crate) fn keep(req: &Refused<'_>, floor: Floor) -> Result<Kept, String> {
    let body = req.body.cloned();
    let query: BTreeMap<String, String> =
        req.params.iter().filter(|(k, _)| !crate::permission::generic::is_stamp_key(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let size = shown_detail(&query, body.as_ref()).chars().count();
    if size > SHOWN_MAX_CHARS {
        return Err(format!("A card shows the whole request, and this one is too long to show ({size} characters, at most {SHOWN_MAX_CHARS}): send a shorter one, or ask your person to do it."));
    }
    let method = req.method.to_ascii_uppercase();
    let hash = content_hash(&method, req.path, &query, body.as_ref());
    let now = now();
    let mut all = kept();
    all.retain(|k| k.expires_at > now);
    if let Some(k) = all.iter().find(|k| k.workspace_id == req.workspace_id && k.hash == hash && !k.ran) {
        return Ok(k.clone());
    }
    if all.len() >= MAX_KEPT {
        all.remove(0);
    }
    let simple = uuid::Uuid::new_v4().simple().to_string();
    let k = Kept {
        id: format!("rq_{}", &simple[..20]),
        workspace_id: req.workspace_id.to_string(),
        method,
        path: req.path.to_string(),
        query,
        body,
        hash,
        floor,
        expires_at: now + TTL_SECS,
        ran: false,
    };
    all.push(k.clone());
    Ok(k)
}

/// The kept request with this `ref`.
pub(crate) fn lookup(id: &str) -> Option<Kept> {
    kept().iter().find(|k| k.id == id).cloned()
}

const GONE: &str = "The exact request is gone (its 15 minutes ran out, or the server restarted): run your command again for a new card.";
const RAN: &str = "This exact request already ran once: run your command again for a new card.";
const EXPIRED: &str = "This card's 15 minutes ran out before it was allowed: run your command again for a new card.";
const CHANGED: &str = "The request changed after it was asked, so it no longer matches its card: run your command again for a new card.";
const NOT_YOURS: &str = "That request was asked by another workspace.";

/// Why the kept request can't run now for `ctx`, or the request.
fn usable(ctx: &Ctx) -> Result<Kept, &'static str> {
    let (Some(id), Some(hash)) = (text_param(ctx, "ref"), text_param(ctx, "hash")) else {
        return Err("name ref= and hash= as the refusal printed them");
    };
    let k = lookup(id).ok_or(GONE)?;
    if k.workspace_id != ctx.workspace_id {
        return Err(NOT_YOURS);
    }
    if k.ran {
        return Err(RAN);
    }
    if now() >= k.expires_at {
        return Err(EXPIRED);
    }
    if k.hash != hash || k.hash_now() != hash {
        return Err(CHANGED);
    }
    if crate::permission::request_refs::refusal(&k.workspace_id, &k.path, &HashMap::new(), k.body.as_ref()).is_some() {
        return Err(crate::permission::request_refs::NO_LONGER);
    }
    Ok(k)
}

/// Mark the request as run, once: the same checks as [`usable`] under one
/// lock, so two Allows never both run it.
fn take(ctx: &Ctx) -> Result<Kept, &'static str> {
    let (Some(id), Some(hash)) = (text_param(ctx, "ref"), text_param(ctx, "hash")) else {
        return Err("name ref= and hash= as the refusal printed them");
    };
    let now = now();
    let mut all = kept();
    let k = all.iter_mut().find(|k| k.id == id).ok_or(GONE)?;
    if k.workspace_id != ctx.workspace_id {
        return Err(NOT_YOURS);
    }
    if k.ran {
        return Err(RAN);
    }
    if now >= k.expires_at {
        return Err(EXPIRED);
    }
    if k.hash != hash || k.hash_now() != hash {
        return Err(CHANGED);
    }
    k.ran = true;
    Ok(k.clone())
}

// ── words and floor ─────────────────────────────────────────────────

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// The request's query and body as the card shows them: all of both. A
/// character that wouldn't be seen, or would reorder what is around it, is
/// spelled out.
fn shown_detail(query: &BTreeMap<String, String>, body: Option<&Value>) -> String {
    let q = query_string(query);
    let text = match (q.is_empty(), body) {
        (true, None) => "with no query or body".to_string(),
        (false, None) => format!("query {q}"),
        (true, Some(b)) => format!("body {b}"),
        (false, Some(b)) => format!("query {q}, body {b}"),
    };
    text.chars().flat_map(|c| if is_unseen(c) { c.escape_unicode().collect::<Vec<_>>() } else { vec![c] }).collect()
}

fn is_unseen(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{AD}' | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E007F}')
}

/// `{asks_owner}`: why an Owner answers a preset's card.
const ASKS_OWNER: &str = "Only an Owner can allow this: the preset hands out a vault secret that not every workspace has a grant for. ";

/// `{method}`, `{route}`, `{what}`, `{detail}`, `{short}` and `{asks_owner}` from the kept
/// request, never the agent's words.
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != ACTION {
        return None;
    }
    let mut out = ctx.clone();
    let named = text_param(ctx, "ref");
    let k = named.and_then(lookup).filter(|k| k.workspace_id == ctx.workspace_id);
    let asks_owner = k.as_ref().is_some_and(|k| k.floor == Floor::Owner && crate::permission::request_refs::needs_owner(&k.path, k.body.as_ref()));
    out.params.insert("asks_owner".into(), json!(if asks_owner { ASKS_OWNER } else { "" }));
    let (method, route, what, detail, short) = match k {
        // `permission list`: no request named yet.
        None if named.is_none() => (
            "<method>".to_string(),
            "<route>".to_string(),
            "a request you were refused".to_string(),
            "with its exact query and body".to_string(),
            "<sha256>".to_string(),
        ),
        Some(k) => {
            let detail = shown_detail(&k.query, k.body.as_ref());
            (k.method.clone(), k.path.clone(), crate::permission::generic::describe(&k.path), detail, k.hash[..12].to_string())
        }
        None => ("?".to_string(), "(gone)".to_string(), GONE.to_string(), "-".to_string(), "-".to_string()),
    };
    out.params.insert("method".into(), json!(method));
    out.params.insert("route".into(), json!(route));
    out.params.insert("what".into(), json!(what));
    out.params.insert("detail".into(), json!(detail));
    out.params.insert("short".into(), json!(short));
    Some(out)
}

/// The card's floor: the kept route's own ([`Kept::floor`]).
pub(crate) fn floor_for(action: &str, ctx: &Ctx) -> Option<Floor> {
    if action != ACTION {
        return None;
    }
    text_param(ctx, "ref").and_then(lookup).map(|k| k.floor)
}

fn check(ctx: &Ctx) -> Check {
    match usable(ctx) {
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why.to_string()),
    }
}

// ── who may run it ──────────────────────────────────────────────────

/// The person who clicked may run this route now: the owner token always;
/// a login at the route's own floor with its **current** role. A route no
/// login may use is the owner token's: the card stays open for the owner
/// at the desktop (nothing is decided).
fn may_run(k: &Kept, who: &Answerer) -> Result<(), Applied> {
    let user = match who {
        Answerer::OwnerToken => return Ok(()),
        Answerer::Login { user, .. } => user,
        // An agent never runs another agent's refused request as a person.
        Answerer::AdminAgent(_) => {
            return Err(Applied::Refused {
                code: "action_card_person_only".into(),
                message: "An admin agent never answers this card: a person runs the request.".into(),
            })
        }
    };
    let Some(role) = k2_core::connect_users::role_for_user(user) else {
        return Err(Applied::Refused { code: "role_required".into(), message: "that login no longer exists on this server".into() });
    };
    let row = crate::routes::route_policy::lookup(&k.path);
    let floor = row.and_then(|r| if k.method == "POST" { r.post.or(r.get) } else { r.get.or(r.post) });
    match floor {
        None | Some(crate::routes::route_policy::Floor::NoLogin) => Err(Applied::Refused {
            code: super::chat_cards::OWNER_IN_PERSON.into(),
            message: "This route takes the owner token, not a login: the owner allows it from the desktop app.".into(),
        }),
        Some(f) if !f.admits(role) => Err(Applied::Refused {
            code: "role_required".into(),
            message: format!("This route needs an {} login; you are signed in as {}.", f.as_wire(), role.as_wire()),
        }),
        Some(_) => Ok(()),
    }
}

// ── running it ──────────────────────────────────────────────────────

/// The run the server makes for an Allow.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Replay {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub body: Option<Value>,
    pub who: Answerer,
}

#[cfg(test)]
type TestRunner = Box<dyn Fn(&Replay) -> Result<(u16, String), String>>;

#[cfg(test)]
thread_local! {
    static TEST_RUNNER: std::cell::RefCell<Option<TestRunner>> = const { std::cell::RefCell::new(None) };
}

/// Tests: run replays through `f` on this thread instead of the daemon.
#[cfg(test)]
pub(crate) fn set_test_runner(f: Option<TestRunner>) {
    TEST_RUNNER.with(|t| *t.borrow_mut() = f);
}

fn run(r: &Replay) -> Result<(u16, String), String> {
    #[cfg(test)]
    return TEST_RUNNER.with(|t| t.borrow().as_ref().map(|f| f(r))).unwrap_or_else(|| Err("no test runner set".to_string()));
    #[cfg(not(test))]
    run_loopback(r)
}

/// One HTTP/1.1 request to this daemon's own loopback port, as `token`.
#[cfg(not(test))]
fn http_once(method: &str, path_and_query: &str, body: &[u8]) -> Result<(u16, String), String> {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::time::Duration;
    let port = k2_core::hook_config::get_port();
    if port == 0 {
        return Err(format!("{} doesn't know its own port yet", product_name!()));
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("connect: {e}"))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(120)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(30)));
    let head = format!(
        "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes()).and_then(|_| s.write_all(body)).map_err(|e| format!("send: {e}"))?;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| format!("read: {e}"))?;
    let status: u16 = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| format!("bad status line: {line}"))?;
    let (mut length, mut chunked) = (None::<usize>, false);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).map_err(|e| format!("read: {e}"))? == 0 || h.trim().is_empty() {
            break;
        }
        let lower = h.to_ascii_lowercase();
        if let Some(v) = lower.strip_prefix("content-length:") {
            length = v.trim().parse().ok();
        }
        if lower.starts_with("transfer-encoding:") && lower.contains("chunked") {
            chunked = true;
        }
    }
    const CAP: usize = 4 * 1024 * 1024;
    let mut out = Vec::new();
    if chunked {
        loop {
            let mut size = String::new();
            r.read_line(&mut size).map_err(|e| format!("read: {e}"))?;
            let n = usize::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16).unwrap_or(0);
            if n == 0 || out.len() + n > CAP {
                break;
            }
            let mut chunk = vec![0u8; n + 2];
            r.read_exact(&mut chunk).map_err(|e| format!("read: {e}"))?;
            out.extend_from_slice(&chunk[..n]);
        }
    } else if let Some(n) = length {
        out = vec![0u8; n.min(CAP)];
        r.read_exact(&mut out).map_err(|e| format!("read: {e}"))?;
    } else {
        r.take(CAP as u64).read_to_end(&mut out).map_err(|e| format!("read: {e}"))?;
    }
    Ok((status, String::from_utf8_lossy(&out).into_owned()))
}

/// The run itself: the owner token, or a one-off session of the person's
/// own login, ended right after.
#[cfg(not(test))]
fn run_loopback(r: &Replay) -> Result<(u16, String), String> {
    let (token, session) = match &r.who {
        Answerer::OwnerToken => (k2_core::hook_config::get_token().to_string(), false),
        Answerer::Login { user, .. } => (k2_core::connect_users::create_session(user), true),
        Answerer::AdminAgent(_) => return Err("an admin agent never runs this card's request".to_string()),
    };
    if token.is_empty() {
        return Err(format!("{} has no owner token yet", product_name!()));
    }
    let mut query = r.query.clone();
    query.insert("token".into(), token.clone());
    let path_and_query = format!("{}?{}", r.path, query_string(&query));
    let body = if r.method == "GET" { Vec::new() } else { r.body.as_ref().map(|b| b.to_string().into_bytes()).unwrap_or_default() };
    let out = http_once(&r.method, &path_and_query, &body);
    if session {
        let _ = k2_core::connect_users::logout_session(&token);
    }
    out
}

// ── the answer, with secrets taken out ──────────────────────────────

/// A JSON answer with every secret taken out: values under secret-named
/// keys become `***`, and secret-shaped text is redacted.
pub(crate) fn scrub(v: Value) -> Value {
    fn go(key: Option<&str>, v: Value) -> Value {
        match v {
            Value::Object(m) => Value::Object(m.into_iter().map(|(k, x)| {
                let x = go(Some(&k), x);
                (k, x)
            }).collect()),
            Value::Array(a) => Value::Array(a.into_iter().map(|x| go(key, x)).collect()),
            Value::String(s) if key.is_some_and(crate::permission::generic::key_is_secret) && !s.trim().is_empty() => Value::String("***".into()),
            Value::String(s) => Value::String(scrub_text(&s)),
            other => other,
        }
    }
    go(None, v)
}

/// Text with its secrets redacted (the agent hook's redaction, and every
/// secret-shaped word).
pub(crate) fn scrub_text(s: &str) -> String {
    if !crate::permission::routes::secret_shaped(s) && k2_core::agent_hooks::tool_line::redact(s) == s.split_whitespace().collect::<Vec<_>>().join(" ") {
        return s.to_string();
    }
    let once = k2_core::agent_hooks::tool_line::redact(s);
    once.split(' ').map(|w| if crate::permission::routes::secret_shaped(w) { "***" } else { w }).collect::<Vec<_>>().join(" ")
}

/// The answer as the card and the agent see it: parsed and scrubbed when
/// it is JSON, else scrubbed text; at most [`ANSWER_MAX_CHARS`].
pub(crate) fn shown_answer(body: &str) -> String {
    let text = match serde_json::from_str::<Value>(body) {
        Ok(v) => scrub(v).to_string(),
        Err(_) => scrub_text(body),
    };
    clip(&text, ANSWER_MAX_CHARS)
}

fn who_words(who: &Answerer) -> String {
    match who {
        Answerer::OwnerToken => "the owner".to_string(),
        Answerer::Login { user, .. } => user.clone(),
        Answerer::AdminAgent(a) => a.stamp(),
    }
}

/// The Access Audit event for a run.
pub(crate) const AUDIT_EVENT: &str = "permission-request-once-run";

/// One Access Audit line per run (Steward 12-08): who clicked, the asking
/// agent (its workspace, handle and session), the card's ref, the request's
/// hash and the request id, what ran and its HTTP status (none: it didn't
/// run). Never the body or the answer.
fn audit_run(ctx: &Ctx, k: &Kept, who: &Answerer, status: Option<u16>) {
    let request = crate::permission::answer::current_request();
    let session = request
        .as_deref()
        .and_then(|id| crate::permission::store::get_by_display_id(id).ok().flatten())
        .and_then(|r| r.session_id);
    let outcome = match status {
        Some(s) => format!("{} {} {} -> HTTP {s}", request.as_deref().unwrap_or("-"), k.method, k.path),
        None => format!("{} {} {} -> did not run", request.as_deref().unwrap_or("-"), k.method, k.path),
    };
    let ev = k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, &who.stamp(), outcome, "-", "-", "cli");
    let detail = json!({
        "clicker": who.stamp(),
        "askingAgent": ctx.workspace_handle,
        "askingWorkspace": ctx.workspace_id,
        "askingSession": session,
        "cardRef": k.id,
        "requestHash": k.hash,
        "request": request,
        "method": k.method,
        "path": k.path,
        "status": status,
    });
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        k2_core::log_debug!("[permission] request.once audit: {e}");
    }
}

/// Allow: the route's floor for the person who clicked, the one run (the
/// hash, single use and time checked under one lock), then the run as them.
fn apply(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let k = match usable(ctx) {
        Ok(k) => k,
        Err(why) => return Applied::Refused { code: "stale".into(), message: why.into() },
    };
    if let Err(refused) = may_run(&k, who) {
        return refused;
    }
    let k = match take(ctx) {
        Ok(k) => k,
        Err(why) => return Applied::Refused { code: "stale".into(), message: why.into() },
    };
    let replay = Replay { method: k.method.clone(), path: k.path.clone(), query: k.query.clone(), body: k.body.clone(), who: who.clone() };
    let (status, body) = match run(&replay) {
        Ok(x) => x,
        Err(e) => {
            audit_run(ctx, &k, who, None);
            return Applied::Refused { code: "run_failed".into(), message: format!("{} {} didn't run: {e}", k.method, k.path) };
        }
    };
    audit_run(ctx, &k, who, Some(status));
    let shown = shown_answer(&body);
    let line = format!("Ran {} {} once as {}: HTTP {status}. The answer: {shown}", k.method, k.path, who_words(who));
    if (200..300).contains(&status) {
        Applied::Done { message: line }
    } else {
        let code = serde_json::from_str::<Value>(&body).ok().map(|v| super::held::error_of(&v, "route_refused").0).unwrap_or_else(|| "route_refused".into());
        Applied::Refused { code, message: line }
    }
}

// ── an agent never approves ─────────────────────────────────────────

/// An answer from an agent's passport (its own, a sidecar's, any agent's)
/// never decides a card. One raised by the answering agent's own workspace
/// is refused `self_approval`; any other agent `action_card_person_only`.
/// The Thread route already refuses passports before it gets here; this
/// is the card core's own check, run on every answer.
pub(crate) fn refuse_self_approval(params: &HashMap<String, String>, reqs: &[PermissionRequest]) -> Result<(), CliResponse> {
    let bound = params.get(crate::caller_workspace::PRINCIPAL_BOUND_KEY).is_some_and(|v| v == "1")
        || params.contains_key(crate::caller_workspace::CELL_SESSION_KEY);
    if !bound {
        return Ok(());
    }
    let ws = crate::caller_workspace::principal_from_params(params)
        .map(|p| p.workspace_uuid)
        .or_else(|| params.get("project_id").cloned())
        .unwrap_or_default();
    let own = reqs.iter().any(|r| r.workspace_id == ws);
    let (code, hint) = if own {
        ("self_approval", "an agent never approves a card it, or another agent of its workspace, raised: a person answers it")
    } else {
        ("action_card_person_only", "an agent never answers a card: a person answers it")
    };
    Err(CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    })
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &SPEC, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

/// Tests: change a kept request's body in place (the "changed body" case).
#[cfg(test)]
pub(crate) fn tamper_body(id: &str, body: Value) {
    if let Some(k) = kept().iter_mut().find(|k| k.id == id) {
        k.body = Some(body);
    }
}

/// Tests: move a kept request's expiry (the "late Allow" case).
#[cfg(test)]
pub(crate) fn set_expires_at(id: &str, at: i64) {
    if let Some(k) = kept().iter_mut().find(|k| k.id == id) {
        k.expires_at = at;
    }
}
