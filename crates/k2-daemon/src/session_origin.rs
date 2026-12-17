//! How K2 started a session (0.46.18): the one thing
//! [`crate::sidecar_routes::caller_from_session`] reads to tell a person's
//! own shell tab from an agent.
//!
//! Before 0.46.18 the caller was classed by the program its session ran (a
//! known LLM CLI was an agent, anything else a shell tab). The program is
//! the agent's own choice (an AGENT.md `launch:` block can say `bash`, `npx`
//! or a wrapper), so the class now comes from the spawn instead:
//!
//! - [`SessionOrigin::PersonShellTab`]: a person's K2 client opened a plain
//!   shell tab. Only `/cli/sessions/v2/spawn` called with a person's
//!   credential (the owner token or a Connect login) can record it, only for
//!   a `tab-*` key, and only when K2 starts the plain login shell
//!   ([`k2_core::cli_folder_trust::needs_gate`] is false). That is the
//!   person's terminal; what they type in it is theirs.
//! - [`SessionOrigin::Agent`]: everything else K2 starts (the workspace
//!   agent's pinned chat, heartbeats, sidecars, hires, `k2 terminal spawn`,
//!   remote-session shells, `/v1` sessions, a person's LLM tab).
//!
//! Fail closed: a live session with no recorded origin is an agent. The
//! origin rides the k2-ptyd meta (`origin`), so an adopted session keeps
//! it across a daemon restart; a session an older daemon left in k2-ptyd
//! (no `origin` in its meta) is an agent's ([`from_meta`]) until the person
//! opens a new tab.

use std::collections::HashMap;
use std::sync::Mutex;

use k2_core::session::SessionId;

/// How K2 started a session. See the module doc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionOrigin {
    /// A person's K2 client opened a plain shell tab.
    PersonShellTab,
    /// K2 started it for an agent (or for anything that isn't a person's
    /// own shell tab).
    Agent,
}

impl SessionOrigin {
    /// The k2-ptyd meta value.
    pub fn as_str(self) -> &'static str {
        match self {
            SessionOrigin::PersonShellTab => "person_shell_tab",
            SessionOrigin::Agent => "agent",
        }
    }

    /// A k2-ptyd meta value; an unknown one is an agent (fail closed).
    pub fn parse(raw: &str) -> SessionOrigin {
        match raw {
            "person_shell_tab" => SessionOrigin::PersonShellTab,
            _ => SessionOrigin::Agent,
        }
    }
}

/// The k2-ptyd meta key.
pub const META_KEY: &str = "origin";

static ORIGINS: Mutex<Option<HashMap<SessionId, SessionOrigin>>> = Mutex::new(None);

/// Record how K2 started `id`. Called at spawn (and at adoption) before
/// the session is registered, so no caller ever sees it unclassified.
pub fn record(id: SessionId, origin: SessionOrigin) {
    let mut g = ORIGINS.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).insert(id, origin);
}

/// How K2 started `id`; `None` when nothing was recorded (callers treat
/// that as [`SessionOrigin::Agent`]).
pub fn of(id: &SessionId) -> Option<SessionOrigin> {
    let g = ORIGINS.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(id).copied())
}

/// The session ended (`v2_session_map::unregister`).
pub fn forget(id: &SessionId) {
    let mut g = ORIGINS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(m) = g.as_mut() {
        m.remove(id);
    }
    drop(g);
    let mut o = OPENERS.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(m) = o.as_mut() {
        m.remove(id);
    }
}

// ── the person floor for shells (0.46.20) ───────────────────
//
// A shell is the server's own OS user, so a new one needs an Admin or
// Owner login. A Member or Voice & Chat login opens only agent tabs (Chat,
// LLM): on every session door (`/cli/sessions/v2/spawn`,
// `/cli/terminal/create`, `/cli/terminal/spawn`, `spawn-background`,
// `/cli/agents/launch`) it starts only a known agent CLI, by its bare name,
// found on K2's own path. It reads, types into, resizes, closes and lists
// only its own sessions and agent sessions, never a shell someone else
// opened. Live sessions keep running; reattaching one is unchanged.

/// The person's door that started a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Door {
    /// `/cli/sessions/v2/spawn`: the only door a shell tab is opened by.
    V2Spawn,
    /// `/cli/terminal/create` (a legacy terminal).
    Create,
    /// `/cli/terminal/spawn`, `spawn-background`.
    TerminalSpawn,
}

/// Who opened a session through a person's door (`owner` or
/// `login:<username>`) and by which door. Recorded only when that call
/// created the session. In memory: after a daemon restart a session has no
/// recorded opener, so a Member owns none of them (fail closed).
static OPENERS: Mutex<Option<HashMap<SessionId, (String, Door)>>> = Mutex::new(None);

/// The opener label for a token: `owner` or `login:<username>` (`None`:
/// not the owner token and not a live login).
pub fn opener_of(token: Option<&str>, owner_token: &str) -> Option<String> {
    let tok = token.map(str::trim).filter(|t| !t.is_empty())?;
    if !owner_token.is_empty() && tok == owner_token {
        return Some("owner".into());
    }
    k2_core::connect_users::validate_session(tok).map(|u| format!("login:{u}"))
}

/// Record who opened `id` and by which door (a session that call created).
/// An earlier record wins: nothing ever takes a session over.
pub fn record_opener(id: SessionId, opener: &str, door: Door) {
    let mut g = OPENERS.lock().unwrap_or_else(|p| p.into_inner());
    g.get_or_insert_with(HashMap::new).entry(id).or_insert_with(|| (opener.to_string(), door));
}

/// Who opened `id`, if a person's door recorded it.
pub fn opener(id: &SessionId) -> Option<String> {
    let g = OPENERS.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(id).map(|(o, _)| o.clone()))
}

/// Who a person's K2 shell tab acts as: the person who opened it, with
/// that person's role now ([`tab_acts_as`], read again on every request).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabActsAs {
    /// The owner token opened it (the owner's own app).
    OwnerToken,
    /// A live login opened it; `role` is its role now.
    Login { username: String, role: k2_core::connect_users::Role },
    /// The login that opened it is gone or disabled.
    LoginGone,
    /// No opener is recorded: the tab was open before the daemon
    /// restarted (openers are kept in memory), or no session id came.
    Unknown,
}

/// The refusal's words for [`TabActsAs::Unknown`].
pub const SHELL_OPENER_UNKNOWN: &str = concat!(
    k2_core::product_name!(),
    " can't tell who opened this shell tab (it was open before ",
    k2_core::product_name!(),
    " restarted): open a new tab and run it there"
);

/// The refusal's words for [`TabActsAs::LoginGone`].
pub const SHELL_OPENER_GONE: &str = "the login that opened this shell tab can't sign in any more: sign in and open a new tab";

/// What the shell tab `session_id` acts as: its recorded opener, with
/// that login's live role (`k2_core::connect_users::login_rights`: an
/// account that is gone or disabled holds nothing).
pub fn tab_acts_as(session_id: &str) -> TabActsAs {
    let opener = SessionId::parse(session_id.trim()).and_then(|id| opener(&id));
    tab_acts_as_opener(opener.as_deref(), &|u| k2_core::connect_users::login_rights(u).ok().flatten().map(|r| r.role))
}

/// [`tab_acts_as`] for a recorded opener (`owner`, `login:<username>`),
/// with `live_role` saying a login's role now (`None`: gone or disabled).
pub fn tab_acts_as_opener(opener: Option<&str>, live_role: &dyn Fn(&str) -> Option<k2_core::connect_users::Role>) -> TabActsAs {
    match opener {
        None => TabActsAs::Unknown,
        Some("owner") => TabActsAs::OwnerToken,
        Some(o) => match o.strip_prefix("login:").filter(|u| !u.is_empty()) {
            Some(u) => match live_role(u) {
                Some(role) => TabActsAs::Login { username: u.to_string(), role },
                None => TabActsAs::LoginGone,
            },
            None => TabActsAs::Unknown,
        },
    }
}

/// [`tab_acts_as`] for a TCP request whose caller is a K2 shell tab: the
/// passport it presented names the session, read in the order
/// [`crate::sidecar_routes::caller_from_tcp`] reads it (`token=`, else the
/// bearer). `None` for any other caller.
pub fn tab_of_tcp(caller: &crate::sidecar_routes::Caller, query: &str, bearer: Option<&str>) -> Option<TabActsAs> {
    if !matches!(caller, crate::sidecar_routes::Caller::Shell { .. }) {
        return None;
    }
    let presented = crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))?;
    let v = crate::session_token::validate_hook(presented)?;
    Some(tab_acts_as(&v.session_id))
}

/// The name a person's change from a K2 shell tab is stamped with: the
/// person who opened the tab (the owner token's tab: the owner's name, by
/// the 0.46.0 rule). A tab that can't be placed (`None`, a gone login, an
/// unknown opener) is `fallback`: the tab itself.
pub fn tab_stamp(tab: Option<&TabActsAs>, fallback: impl FnOnce() -> String) -> String {
    match tab {
        Some(TabActsAs::OwnerToken) => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),
        Some(TabActsAs::Login { username, .. }) => username.clone(),
        Some(TabActsAs::LoginGone | TabActsAs::Unknown) | None => fallback(),
    }
}

fn opener_door(id: &SessionId) -> Option<(String, Door)> {
    let g = OPENERS.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().and_then(|m| m.get(id).cloned())
}

/// Is `id` the login `user`'s own session? Its opener was recorded for
/// that login, and a person's shell tab counts only when its own v2 spawn
/// recorded it (no other door can claim one).
pub fn owns(user: &str, id: &SessionId) -> bool {
    match opener_door(id) {
        Some((o, door)) if o == format!("login:{user}") => of(id) != Some(SessionOrigin::PersonShellTab) || door == Door::V2Spawn,
        _ => false,
    }
}

/// The username of a live Connect login below Admin (Member, Voice &
/// Chat). `None`: the owner token, an Owner or Admin login, a passport, a
/// grant, or nothing valid.
pub fn below_admin_login(token: Option<&str>) -> Option<String> {
    let tok = token.map(str::trim).filter(|t| !t.is_empty())?;
    let user = k2_core::connect_users::validate_session(tok)?;
    let role = k2_core::connect_users::role_for_user(&user);
    if role.is_some_and(k2_core::connect_users::can_manage_users) {
        None
    } else {
        Some(user)
    }
}

/// Where `name` is on K2's own path (the daemon's `PATH`, never a
/// caller's): the first regular file by that name.
fn on_k2_path(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|c| c.is_file())
}

/// Is `program` a known agent CLI a login below Admin may start? A bare
/// name (no folder), or exactly the file that name is on K2's own path:
/// never `/any/folder/claude`. `through_shell`: the door runs it as
/// `<shell> -lc`, so only one bare word counts (no arguments, no shell
/// syntax).
pub fn member_may_start(program: Option<&str>, through_shell: bool) -> bool {
    let Some(p) = program.map(str::trim).filter(|p| !p.is_empty()) else { return false };
    if p.chars().any(|c| c.is_whitespace() || ";&|<>$`()'\"*?[]{}~".contains(c)) {
        return false;
    }
    let has_folder = p.contains('/') || p.contains('\\');
    if has_folder {
        if through_shell {
            return false;
        }
        let name = std::path::Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or("");
        let named = std::fs::canonicalize(p).ok();
        let k2s = on_k2_path(name).and_then(|f| std::fs::canonicalize(f).ok());
        if named.is_none() || named != k2s {
            return false;
        }
        return is_agent_cli_name(name);
    }
    is_agent_cli_name(p)
}

fn is_agent_cli_name(name: &str) -> bool {
    // `cursor` is the Cursor editor's launcher, not an agent tab.
    if name.eq_ignore_ascii_case("cursor") {
        return false;
    }
    k2_core::workspace_session_handles::is_harness_command(Some(name)) || k2_core::terminal::agent_spawn_guard::is_agent_cli(name)
}

/// May the login below Admin `user` use this live v2 session (read, type,
/// resize, close, see it listed)? Its own sessions, yes; a person's shell
/// tab it didn't open (an Admin's included), no; any other session only
/// when it runs a known agent CLI (the workspace's Chat, an LLM tab), never
/// a shell someone else started.
pub fn member_may_type(user: &str, id: &SessionId, program: Option<&str>) -> bool {
    if owns(user, id) {
        return true;
    }
    if of(id) == Some(SessionOrigin::PersonShellTab) {
        return false;
    }
    member_may_start(program, false)
}

/// [`member_may_type`] for any session id: a live v2 session by its rule;
/// anything else (a legacy terminal, an unknown id) only when the login
/// opened it.
pub fn member_may_use(user: &str, id: &str) -> bool {
    let Some(sid) = SessionId::parse(id.trim()) else { return false };
    match crate::v2_session_map::lookup_by_session_id(&sid) {
        Some(s) => member_may_type(user, &sid, s.program.as_deref()),
        None => owns(user, &sid),
    }
}

/// [`member_may_use`] for a session named by id or by its v2 key.
pub fn member_may_use_named(user: &str, named: &str) -> bool {
    let named = named.trim();
    if SessionId::parse(named).is_some() {
        return member_may_use(user, named);
    }
    match crate::v2_session_map::lookup_by_agent_name(named) {
        Some(s) => member_may_type(user, &s.session_id, s.program.as_deref()),
        None => false,
    }
}

fn refuse() -> crate::cli_response::CliResponse {
    crate::v2_spawn::shell_tab_needs_admin_response()
}

/// The routes that start a session through the generic door, and the
/// routes that read or describe one session by `id` (or `session`).
const SPAWN_ROUTES: &[&str] = &["/cli/terminal/spawn", "/cli/terminal/spawn-background"];
const ONE_SESSION_GETS: &[&str] = &["/cli/terminal/get-grid", "/cli/terminal/foreground-cmd", "/cli/terminal/exists"];
/// Routes that act on the session named by `id` and/or `session` (query or
/// form): every key present must name a session the Member may use.
const BY_ID_OR_SESSION: &[&str] = &["/cli/sessions/resize", "/cli/sessions/label"];

/// The keys a request may name a session by.
const SESSION_KEYS: &[&str] = &["id", "session", "session_id", "sessionId", "agent_name"];

/// The floor for the routes the generic door serves, before the handler
/// runs: `Some` is the refusal for a login below Admin.
/// - `/cli/terminal/spawn`, `spawn-background`: one bare agent CLI word,
///   under a key K2 makes (never a caller's `terminal-…` key);
/// - `/cli/agents/launch`: an explicit `command` the same way (none: the
///   workspace's own agent);
/// - `/cli/terminal/write`: only into a session it owns ([`owns`]);
/// - reads and descriptions of one session (`terminal/read`, `classify`,
///   `get-grid`, `foreground-cmd`, `exists`) and `sessions/resize`,
///   `sessions/label`: only a session it may use (every key it names).
pub fn terminal_gate(path: &str, token: Option<&str>, params: &HashMap<String, String>) -> Option<crate::cli_response::CliResponse> {
    let gated = SPAWN_ROUTES.contains(&path)
        || ONE_SESSION_GETS.contains(&path)
        || BY_ID_OR_SESSION.contains(&path)
        || matches!(path, "/cli/agents/launch" | "/cli/terminal/write" | "/cli/terminal/read" | "/cli/terminal/classify");
    if !gated {
        return None;
    }
    let user = below_admin_login(token)?;
    let param = |k: &str| params.get(k).map(String::as_str).filter(|s| !s.trim().is_empty());
    let ok = match path {
        p if SPAWN_ROUTES.contains(&p) => {
            member_may_start(param("command"), true) && !param("agent").is_some_and(|a| a.trim().starts_with("terminal-"))
        }
        "/cli/agents/launch" => param("command").is_none_or(|c| member_may_start(Some(c), true)),
        "/cli/terminal/write" => param("id").and_then(SessionId::parse).is_some_and(|id| owns(&user, &id)),
        "/cli/terminal/read" | "/cli/terminal/classify" => {
            crate::terminal_routes::screen_session_id(params).is_some_and(|id| member_may_use(&user, &id))
        }
        p if BY_ID_OR_SESSION.contains(&p) => {
            let named: Vec<&str> = ["id", "session"].iter().filter_map(|k| param(k)).collect();
            !named.is_empty() && named.iter().all(|n| member_may_use_named(&user, n))
        }
        _ => param("id").is_some_and(|id| member_may_use_named(&user, id)),
    };
    (!ok).then(refuse)
}

/// The one key each body route acts on.
fn acting_key(path: &str) -> &'static str {
    match path {
        "/cli/terminal/pin-size" => "session",
        "/cli/sessions/v2/close" | "/cli/sessions/v2/refresh" => "agent_name",
        _ => "id",
    }
}

/// A session a request names, as one comparable string: a v2 key resolves
/// to its live session's id; anything else is taken as given.
fn resolve_named(named: &str) -> String {
    let named = named.trim();
    if SessionId::parse(named).is_some() {
        return named.to_string();
    }
    crate::v2_session_map::lookup_by_agent_name(named).map(|s| s.session_id.to_string()).unwrap_or_else(|| named.to_string())
}

/// The floor for a POST that names one session in its JSON body: terminal
/// kill, kill-foreground, resize, scroll, set-focus, pin-size,
/// lifecycle-write and v2 close/refresh. A login below Admin acts only on a
/// session it may use, checked on the key the route acts on ([`acting_key`]);
/// lifecycle-write (raw bytes) only on one it owns. A body whose keys name
/// different sessions is refused.
pub fn body_session_gate(path: &str, token: Option<&str>, body: &[u8]) -> Option<crate::cli_response::CliResponse> {
    let user = below_admin_login(token)?;
    let mut v = serde_json::from_slice::<serde_json::Value>(body).unwrap_or(serde_json::Value::Null);
    // 0.47.5: a v2/close by a client label (`"1"`) is judged on the live
    // session the label maps to, as the close then acts on it.
    if path == "/cli/sessions/v2/close" {
        crate::client_label::resolve_close_body(&mut v);
    }
    let named: Vec<(&str, String)> = SESSION_KEYS
        .iter()
        .filter_map(|k| v.get(*k).and_then(serde_json::Value::as_str).map(|s| (*k, s.to_string())))
        .collect();
    let mut resolved: Vec<String> = named.iter().map(|(_, n)| resolve_named(n)).collect();
    resolved.sort();
    resolved.dedup();
    let one_session = resolved.len() == 1;
    let acting = named.iter().find(|(k, _)| *k == acting_key(path)).map(|(_, n)| n.clone());
    let ok = one_session
        && match (path, acting) {
            (_, None) => false,
            ("/cli/terminal/lifecycle-write", Some(id)) => SessionId::parse(id.trim()).is_some_and(|id| owns(&user, &id)),
            (_, Some(n)) => member_may_use_named(&user, &n),
        };
    (!ok).then(refuse)
}

/// The floor for `/cli/terminal/lifecycle-write` (raw bytes into a legacy
/// terminal by id): a login below Admin writes only into one it owns.
pub fn lifecycle_write_gate(token: Option<&str>, body: &[u8]) -> Option<crate::cli_response::CliResponse> {
    body_session_gate("/cli/terminal/lifecycle-write", token, body)
}

/// Register [`member_may_type`] as the session writer's check
/// (`k2_core::terminal::write_floor`): every write into a live session
/// made for a login below Admin asks it.
pub fn register_write_check() {
    k2_core::terminal::write_floor::set_check(member_may_type);
}

/// Name the login a request acts for, when it is below Admin, for every
/// write into a live session the request makes (`tokens`: every token it
/// carries, bearer and `?token`; any one below Admin counts).
pub fn name_request(tokens: &[Option<&str>]) {
    register_write_check();
    k2_core::terminal::write_floor::set_request(tokens.iter().find_map(|t| below_admin_login(*t)));
    k2_core::terminal::write_floor::set_credential(tokens.iter().flatten().find(|t| !t.is_empty()).map(|t| t.to_string()));
}

/// Who the current request is, when a person's credential made it: `owner`
/// or `login:<username>`. `None`: K2's own work, or no person's credential.
pub fn request_opener() -> Option<String> {
    let token = k2_core::terminal::write_floor::credential()?;
    opener_of(Some(&token), k2_core::hook_config::get_token())
}

/// Run `f` (blocking work) acting for `member`, a login below Admin: every
/// write it makes into a live session passes [`member_may_deliver`].
pub fn with_member_delivery<R>(member: Option<String>, f: impl FnOnce() -> R) -> R {
    register_write_check();
    k2_core::terminal::write_floor::with_acting(member, f)
}

/// May the current work type into session `id` (running `program`)? Always
/// when it acts for no login below Admin; else only where that login may
/// type ([`member_may_type`]).
pub fn member_may_deliver(id: &SessionId, program: Option<&str>) -> bool {
    register_write_check();
    k2_core::terminal::write_floor::may_write(id, program)
}

/// The floor for `/cli/workspace/msg` (both forms): a login below Admin's
/// `command` is a composer command only (as `/cli/terminal/send-message`
/// takes); `Ok` names the login to deliver as ([`with_member_delivery`]).
/// `tokens` are every token the request carries (bearer and `?token`):
/// any one that is a login below Admin puts the request under the floor.
pub fn workspace_msg_floor(
    tokens: &[Option<&str>],
    params: &mut HashMap<String, String>,
) -> Result<Option<String>, crate::cli_response::CliResponse> {
    let Some(user) = tokens.iter().find_map(|t| below_admin_login(*t)) else {
        return Ok(None);
    };
    match crate::workspace_msg::normalize_composer_slash_command(params.get("command").map_or("", String::as_str)) {
        Ok(Some(c)) => {
            params.insert("command".to_string(), c.to_string());
        }
        Ok(None) => {
            params.remove("command");
        }
        Err(_) => return Err(refuse()),
    }
    Ok(Some(user))
}

/// The floor for `/cli/terminal/send-message` (a stamped message typed
/// into a live session): a login below Admin sends only where it may type
/// ([`member_may_type`]): its own sessions and agent Chats, never a shell
/// someone else opened.
pub fn send_message_gate(token: Option<&str>, session_id: &str) -> Option<crate::cli_response::CliResponse> {
    let user = below_admin_login(token)?;
    let ok = SessionId::parse(session_id).is_some_and(|id| {
        let program = crate::v2_session_map::lookup_by_session_id(&id).and_then(|s| s.program.clone());
        member_may_type(&user, &id, program.as_deref())
    });
    (!ok).then(refuse)
}

/// The floor for the grid and byte streams (`?session=`): a login below
/// Admin watches only a session it may use.
pub fn stream_gate(token: Option<&str>, session: &str) -> Option<crate::cli_response::CliResponse> {
    let user = below_admin_login(token)?;
    (!member_may_use(&user, session)).then(refuse)
}

/// [`stream_gate`] for a stream's query (`?session=`): the grid, bytes
/// and subscribe sockets (0.46.20: a login below Admin watches only a
/// session it may use), before the upgrade.
pub fn stream_gate_params(token: Option<&str>, params: &HashMap<String, String>) -> Option<crate::cli_response::CliResponse> {
    stream_gate(token, params.get("session").map(String::as_str).unwrap_or(""))
}

/// Is `id` live in either list (a v2 session or a legacy terminal)?
pub fn id_is_live(id: &str) -> bool {
    let live_v2 = SessionId::parse(id.trim()).is_some_and(|sid| crate::v2_session_map::lookup_by_session_id(&sid).is_some());
    live_v2 || k2_core::terminal::shared().lock().exists(id.trim())
}

/// The floor for `/cli/terminal/create`: a login below Admin starts only a
/// known agent CLI (the body's `command`, run directly), and only under a
/// new id: one live in either list, or already recorded, is refused (it
/// would reattach someone else's session).
pub fn create_gate(token: Option<&str>, body: &[u8]) -> Option<crate::cli_response::CliResponse> {
    below_admin_login(token)?;
    let v = serde_json::from_slice::<serde_json::Value>(body).unwrap_or(serde_json::Value::Null);
    let command = v.get("command").and_then(serde_json::Value::as_str);
    let id = v.get("id").and_then(serde_json::Value::as_str).unwrap_or("");
    let fresh = SessionId::parse(id.trim()).is_some_and(|sid| opener(&sid).is_none() && of(&sid).is_none()) && !id_is_live(id);
    (!(fresh && member_may_start(command, false))).then(refuse)
}

/// After a person's door answered: record the opener of the session that
/// call created. `created`: the door knows it made a new session (the
/// caller checked the id wasn't live before); a 200 that reattached
/// (`reused`) records nothing.
pub fn note_person_spawn(status: &str, body: &str, opener_label: Option<&str>, door: Door, created: bool) {
    let Some(opener_label) = opener_label else { return };
    if !created || !status.starts_with("200") {
        return;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return };
    if v.get("reused").and_then(serde_json::Value::as_bool) == Some(true) {
        return;
    }
    let id = ["sessionId", "session_id", "terminalId", "id"]
        .iter()
        .find_map(|k| v.get(*k).and_then(serde_json::Value::as_str))
        .and_then(SessionId::parse);
    if let Some(id) = id {
        record_opener(id, opener_label, door);
    }
}

/// The listings a login below Admin reads: other people's shells are left
/// out (ids and titles). `terminal/list-running` (legacy terminals: its
/// own only), `sessions/list-for-workspace` (sessions it may use) and
/// `sessions/lookup-by-agent` (a session it may not use answers as not
/// live). Any other path, or anyone else: unchanged.
pub fn filter_listing(path: &str, token: Option<&str>, resp: crate::cli_response::CliResponse) -> crate::cli_response::CliResponse {
    if !matches!(path, "/cli/terminal/list-running" | "/cli/sessions/list-for-workspace" | "/cli/sessions/lookup-by-agent" | "/cli/workspace/tab-titles" | "/cli/companion/sessions" | "/cli/agents/running") {
        return resp;
    }
    let Some(user) = below_admin_login(token) else { return resp };
    if !resp.status.starts_with("200") {
        return resp;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&resp.body) else { return resp };
    let key = |item: &serde_json::Value, k: &str| item.get(k).and_then(serde_json::Value::as_str).map(str::to_string);
    match path {
        "/cli/terminal/list-running" | "/cli/sessions/list-for-workspace" | "/cli/companion/sessions" | "/cli/agents/running" => {
            let k = if path == "/cli/sessions/list-for-workspace" { "sessionId" } else { "terminalId" };
            if let Some(items) = v.as_array_mut() {
                items.retain(|item| key(item, k).is_some_and(|id| member_may_use(&user, &id)));
            }
        }
        "/cli/workspace/tab-titles" => {
            let hidden = hidden_tabs(&user);
            if let Some(items) = v.as_array_mut() {
                items.retain(|item| key(item, "tabId").is_none_or(|t| !hidden.contains(&t)));
            }
        }
        _ => {
            let visible = key(&v, "sessionId").is_none_or(|id| member_may_use(&user, &id));
            if !visible {
                v["sessionId"] = serde_json::Value::Null;
                v["sessionAlive"] = serde_json::Value::Bool(false);
                v["isV2"] = serde_json::Value::Bool(false);
            }
        }
    }
    crate::cli_response::CliResponse { body: v.to_string(), ..resp }
}

/// May the login below Admin `user` see this `/cli/sessions/events` frame?
/// A session added that it may not use is left out, and its key kept in
/// `hidden` so its removal is left out too; a rename is shown only for a
/// live session it may use. Every other frame: unchanged.
pub fn member_may_see_event(user: &str, event: &crate::session_events::SessionEvent, hidden: &mut std::collections::HashSet<String>) -> bool {
    use crate::session_events::SessionEvent;
    match event {
        SessionEvent::SessionAdded { session_id, agent_name, .. } => {
            let ok = member_may_use(user, session_id);
            if !ok {
                hidden.insert(agent_name.clone());
                hidden.insert(session_id.clone());
            }
            ok
        }
        SessionEvent::SessionRemoved { agent_name, .. } => !hidden.remove(agent_name),
        SessionEvent::SessionRenamed { pane_group_id, .. } => pane_group_id
            .as_deref()
            .and_then(|p| crate::v2_session_map::lookup_by_agent_name(&format!("tab-{p}")))
            .is_some_and(|s| member_may_type(user, &s.session_id, s.program.as_deref())),
        // Status, activity, address and tab-title frames of a session it
        // may not use (or a tab holding one) are left out too.
        SessionEvent::SessionActivityChanged { agent_name, .. } => !hidden.contains(agent_name) && live_named_visible(user, agent_name),
        SessionEvent::AgentStatusChanged { pane_id, .. } => !hidden.contains(pane_id) && live_id_visible(user, pane_id),
        SessionEvent::SessionAddressChanged { pane_group_id, .. } => {
            pane_group_id.as_deref().is_none_or(|p| live_named_visible(user, &format!("tab-{p}")))
        }
        SessionEvent::TabTitleChanged { tab_id, .. } => member_may_see_tab(user, tab_id),
        _ => true,
    }
}

/// Visible to `user` unless the v2 session under key `name` is live and
/// it may not type into it.
fn live_named_visible(user: &str, name: &str) -> bool {
    crate::v2_session_map::lookup_by_agent_name(name).is_none_or(|s| member_may_type(user, &s.session_id, s.program.as_deref()))
}

/// [`live_named_visible`] for a session id.
fn live_id_visible(user: &str, id: &str) -> bool {
    SessionId::parse(id.trim())
        .and_then(|sid| crate::v2_session_map::lookup_by_session_id(&sid))
        .is_none_or(|s| member_may_type(user, &s.session_id, s.program.as_deref()))
}

/// The renderer tabs (ids, from the saved layouts) a login below Admin
/// may not see: a tab holding a live `tab-<pane>` session it may not type
/// into (another person's shell tab).
fn hidden_tabs(user: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    let Ok(layouts) = k2_core::db_ops::workspace_layout_load_all_read() else { return out };
    for layout in layouts {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&layout.layout_json) else { continue };
        for tab in crate::companion_routes::find_tabs_array(&v).into_iter().flatten() {
            let Some(id) = tab.get("id").and_then(serde_json::Value::as_str) else { continue };
            let panes = tab.get("paneGroups").and_then(serde_json::Value::as_object);
            if panes.is_some_and(|m| m.keys().any(|pg| !live_named_visible(user, &format!("tab-{pg}")))) {
                out.insert(id.to_string());
            }
        }
    }
    out
}

/// May the login below Admin `user` see (and rename) renderer tab
/// `tab_id`? Not one holding a session it may not use ([`hidden_tabs`]).
pub fn member_may_see_tab(user: &str, tab_id: &str) -> bool {
    !hidden_tabs(user).contains(tab_id)
}

/// The floor for `/cli/workspace/set-tab-title`: a login below Admin
/// renames only a tab it may see ([`member_may_see_tab`]).
pub fn tab_title_gate(token: Option<&str>, body: &[u8]) -> Option<crate::cli_response::CliResponse> {
    let user = below_admin_login(token)?;
    let v = serde_json::from_slice::<serde_json::Value>(body).unwrap_or(serde_json::Value::Null);
    let tab = v.get("tabId").and_then(serde_json::Value::as_str).unwrap_or("");
    (!member_may_see_tab(&user, tab)).then(refuse)
}

/// `/cli/terminal/compose-history` for a login below Admin: only the lines
/// it sent itself (others' typed text stays theirs).
pub fn filter_compose_history(body: String, user: &str) -> String {
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&body) else { return body };
    if let Some(items) = v.get_mut("items").and_then(serde_json::Value::as_array_mut) {
        items.retain(|i| i.get("author").and_then(serde_json::Value::as_str) == Some(user));
    }
    v.to_string()
}

/// Is this a person's own shell tab? Only for a spawn a person's client
/// asked for (`opened_by_person`): a `tab-*` key running the plain login
/// shell (no command beyond it, no args but `-l`/`-i`, no env beyond K2's
/// own). Anything else, a harness, a wrapper, a canonical or heartbeat
/// key, is an agent.
pub fn for_spawn(
    opened_by_person: bool,
    agent_name: &str,
    program: Option<&str>,
    args: &[String],
    env: &HashMap<String, String>,
) -> SessionOrigin {
    if opened_by_person
        && k2_core::workspace_session_handles::is_tab_agent_name(agent_name)
        && !k2_core::cli_folder_trust::needs_gate(program, args, env)
    {
        SessionOrigin::PersonShellTab
    } else {
        SessionOrigin::Agent
    }
}

/// The origin for an adopted session, from its k2-ptyd meta. A session an
/// older daemon (0.46.5–0.46.17) left in k2-ptyd has no `origin` there and
/// is always an agent's, whatever its key or program (fail closed): its
/// shape can't prove a person opened it. A person gets a shell tab again by
/// opening a new tab, which records its origin.
pub fn from_meta(meta: &serde_json::Value) -> SessionOrigin {
    match meta.get(META_KEY).and_then(serde_json::Value::as_str) {
        Some(raw) => SessionOrigin::parse(raw),
        None => SessionOrigin::Agent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// A shell tab acts as its opener: the owner token's tab is the owner
    /// token; a live login's tab is that login at its role now; a login
    /// that is gone or disabled, and an opener that isn't recorded (or
    /// isn't one of the two shapes), are neither.
    #[test]
    fn a_shell_tab_acts_as_its_recorded_opener_with_its_live_role() {
        use k2_core::connect_users::Role;
        let roles = |u: &str| match u {
            "olga" => Some(Role::Owner),
            "ada" => Some(Role::Admin),
            "mel" => Some(Role::Member),
            _ => None,
        };
        assert_eq!(tab_acts_as_opener(Some("owner"), &roles), TabActsAs::OwnerToken);
        assert_eq!(tab_acts_as_opener(Some("login:olga"), &roles), TabActsAs::Login { username: "olga".into(), role: Role::Owner });
        assert_eq!(tab_acts_as_opener(Some("login:ada"), &roles), TabActsAs::Login { username: "ada".into(), role: Role::Admin });
        assert_eq!(tab_acts_as_opener(Some("login:mel"), &roles), TabActsAs::Login { username: "mel".into(), role: Role::Member });
        assert_eq!(tab_acts_as_opener(Some("login:gone"), &roles), TabActsAs::LoginGone);
        for o in ["login:", "olga", "Owner", "owner ", "agent:olga", ""] {
            assert_eq!(tab_acts_as_opener(Some(o), &roles), TabActsAs::Unknown, "{o:?}");
        }
        assert_eq!(tab_acts_as_opener(None, &roles), TabActsAs::Unknown);
        // Through the recorded openers: a tab with no record, or no id.
        let id = SessionId::new();
        record_opener(id, "owner", Door::V2Spawn);
        assert_eq!(tab_acts_as(&id.to_string()), TabActsAs::OwnerToken);
        assert_eq!(tab_acts_as(&SessionId::new().to_string()), TabActsAs::Unknown);
        assert_eq!(tab_acts_as(""), TabActsAs::Unknown);
        assert_eq!(tab_acts_as("s-shell"), TabActsAs::Unknown);
    }

    /// The TCP door finds a shell tab's session from the passport it
    /// presented (`token=` or the bearer), and only for a shell tab.
    #[test]
    fn a_shell_tabs_opener_is_found_from_its_passport_over_tcp() {
        use crate::sidecar_routes::Caller;
        let _home = k2_core::test_env::TempHome::new();
        let id = SessionId::new();
        record_opener(id, "owner", Door::V2Spawn);
        let passport = crate::session_token::mint_session_token(
            &id,
            "pane-shell-tab",
            crate::session_token::HookPrincipal { workspace_uuid: "w-shell".into(), agent_address: "shell".into() },
            crate::session_token::CredMode::ApiKey,
            crate::session_token::Provider::Anthropic,
        );
        let shell = Caller::Shell { project_id: "w-shell".into() };
        assert_eq!(tab_of_tcp(&shell, &format!("token={passport}"), None), Some(TabActsAs::OwnerToken));
        assert_eq!(tab_of_tcp(&shell, "", Some(&passport)), Some(TabActsAs::OwnerToken));
        assert_eq!(tab_of_tcp(&shell, "", None), None, "no passport");
        assert_eq!(tab_of_tcp(&shell, "token=not-a-passport", None), None);
        assert_eq!(tab_of_tcp(&Caller::Owner, &format!("token={passport}"), None), None, "not a shell tab");
    }

    /// A pinned-chat move (swap-canonical, `k2 agent harness`) from a K2
    /// shell tab is stamped with the person who opened it; one that can't
    /// be placed is stamped as the tab, never as the owner. The owner
    /// token's own move keeps the 0.46.0 rule. Bite: stamp every shell tab
    /// as the owner in `owner_or_tab_stamp` and the Admin's tab's move is
    /// the owner's.
    #[test]
    fn a_shell_tabs_pinned_chat_move_is_stamped_with_its_opener() {
        use crate::pinned_chat::owner_or_tab_stamp;
        use crate::sidecar_routes::Caller;
        use k2_core::connect_users::Role;
        let _home = k2_core::test_env::TempHome::new();
        let _db = k2_core::db::scoped_for_test();
        let owner = k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken);
        let shell = Caller::Shell { project_id: "w-stamp".into() };
        let ann = TabActsAs::Login { username: "ann".into(), role: Role::Admin };
        assert_eq!(owner_or_tab_stamp(&shell, Some(&ann)), "ann");
        assert_eq!(owner_or_tab_stamp(&shell, Some(&TabActsAs::OwnerToken)), owner);
        for tab in [None, Some(TabActsAs::Unknown), Some(TabActsAs::LoginGone)] {
            let s = owner_or_tab_stamp(&shell, tab.as_ref());
            assert_ne!(s, owner, "{tab:?}: never the owner");
            assert!(s.ends_with("(shell)"), "{tab:?}: the tab itself: {s}");
        }
        assert_eq!(owner_or_tab_stamp(&Caller::Owner, None), owner);
    }

    #[test]
    fn only_a_persons_plain_tab_is_a_shell_tab() {
        let none = HashMap::new();
        assert_eq!(for_spawn(true, "tab-1", None, &[], &none), SessionOrigin::PersonShellTab);
        assert_eq!(for_spawn(true, "tab-1", Some("$SHELL"), &args(&["-l"]), &none), SessionOrigin::PersonShellTab);
        // Not the person's client: whatever it runs.
        assert_eq!(for_spawn(false, "tab-1", None, &[], &none), SessionOrigin::Agent);
        // Not a tab's key: the pinned chat, a heartbeat, a terminal.
        for key in ["8f0c1d9e-0000-4000-8000-000000000000", "p:hb:daily", "terminal-0a1b2c3d", "remote-shell-g-1", "api-x-1"] {
            assert_eq!(for_spawn(true, key, None, &[], &none), SessionOrigin::Agent, "{key}");
        }
        // A launcher, a wrapper, a harness, a shell with a script or env.
        for (cmd, a) in [
            ("/usr/bin/npx", vec![]),
            ("/opt/agent/run.sh", vec![]),
            ("claude", vec![]),
            ("$SHELL", vec!["-c", "claude -p hi"]),
        ] {
            assert_eq!(for_spawn(true, "tab-1", Some(cmd), &args(&a), &none), SessionOrigin::Agent, "{cmd} {a:?}");
        }
        let env = HashMap::from([("PROMPT_COMMAND".to_string(), "claude".to_string())]);
        assert_eq!(for_spawn(true, "tab-1", None, &[], &env), SessionOrigin::Agent, "env beyond K2's own");
    }

    #[test]
    fn the_record_is_per_session_and_missing_is_none() {
        let (a, b) = (SessionId::new(), SessionId::new());
        record(a, SessionOrigin::PersonShellTab);
        record(b, SessionOrigin::Agent);
        assert_eq!(of(&a), Some(SessionOrigin::PersonShellTab));
        assert_eq!(of(&b), Some(SessionOrigin::Agent));
        assert_eq!(of(&SessionId::new()), None, "never recorded");
        forget(&a);
        assert_eq!(of(&a), None, "forgotten when the session ends");
    }

    #[test]
    fn an_adopted_session_keeps_its_recorded_origin() {
        let meta = json!({ "key": "tab-1", "spawn_site": "v2_spawn", "origin": "person_shell_tab" });
        assert_eq!(from_meta(&meta), SessionOrigin::PersonShellTab);
        let meta = json!({ "key": "tab-1", "spawn_site": "v2_spawn", "origin": "agent" });
        assert_eq!(from_meta(&meta), SessionOrigin::Agent);
        // An unknown value fails closed.
        let meta = json!({ "key": "tab-1", "spawn_site": "v2_spawn", "origin": "owner" });
        assert_eq!(from_meta(&meta), SessionOrigin::Agent);
    }

    /// An older daemon's session (no `origin` in its meta) is an agent's,
    /// whatever its key, spawn site or program: even the exact shape a
    /// person's client made (a plain shell under `tab-*` from `v2_spawn`).
    #[test]
    fn a_session_with_no_origin_is_an_agent_whatever_its_key_or_program() {
        for meta in [
            json!({ "key": "tab-1", "spawn_site": "v2_spawn" }),
            json!({ "key": "tab-1", "spawn_site": "v2_spawn", "program": null, "args": [] }),
            json!({ "key": "tab-1", "spawn_site": "spawn", "program": "bash" }),
            json!({ "key": "8f0c1d9e-0000-4000-8000-000000000000", "spawn_site": "v2_spawn", "program": "bash" }),
            json!({ "key": "p:hb:daily", "spawn_site": "spawn", "program": "/usr/bin/npx" }),
            json!({ "key": "terminal-0a1b2c3d", "spawn_site": "spawn", "program": "/opt/agent/run.sh" }),
            json!({ "key": "tab-1" }),
            json!({}),
            json!(null),
        ] {
            assert_eq!(from_meta(&meta), SessionOrigin::Agent, "{meta}");
        }
    }

    // ── the person floor for shells (0.46.20) ────────────────────────

    struct People {
        _home: crate::test_support::TempHome,
        member: String,
        voice: String,
        admin: String,
    }

    fn people() -> People {
        let home = crate::test_support::TempHome::new();
        use k2_core::connect_users::{self as cu, Role};
        for (name, role) in [("mo", Role::Member), ("vic", Role::VoiceChat), ("ada", Role::Admin)] {
            cu::add_user(name, "a-long-password-1").expect("add");
            cu::set_role(name, role).expect("role");
        }
        People { _home: home, member: cu::create_session("mo"), voice: cu::create_session("vic"), admin: cu::create_session("ada") }
    }

    fn refused(r: Option<crate::cli_response::CliResponse>) {
        let r = r.expect("refused");
        assert_eq!(r.status, "403 Forbidden", "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!(v["code"], crate::v2_spawn::SHELL_TAB_NEEDS_ADMIN, "{v}");
        let words = v["error"].as_str().expect("words");
        assert!(words.contains("Admin or Owner") && words.contains("Ask an Admin or the owner"), "{words}");
    }

    fn params(kv: &[(&str, &str)]) -> HashMap<String, String> {
        kv.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn shell_floor_a_member_starts_only_an_agent_cli() {
        assert!(member_may_start(Some("claude"), false));
        assert!(member_may_start(Some("codex"), false));
        assert!(member_may_start(Some("claude"), true));
        // S1: a full path that isn't where K2's own path finds the name is refused.
        assert!(!member_may_start(Some("/any/dir/claude"), false));
        assert!(!member_may_start(Some("/k2-no-such-dir/bin/codex"), false));
        assert!(!member_may_start(Some("/any/dir/claude"), true), "never a folder through the shell");
        for no in [None, Some(""), Some("bash"), Some("zsh"), Some("$SHELL"), Some("/bin/sh"), Some("python3")] {
            assert!(!member_may_start(no, false), "{no:?}");
        }
        for no in ["claude; bash", "claude && sh", "claude $(sh)", "bash -c claude", "claude|sh"] {
            assert!(!member_may_start(Some(no), true), "{no}");
        }
    }

    /// `/cli/terminal/spawn` and `spawn-background`: a Member or Voice &
    /// Chat login starts only an agent CLI; an Admin starts anything.
    #[test]
    fn shell_floor_terminal_spawn_needs_an_admin_for_a_shell() {
        let p = people();
        for path in ["/cli/terminal/spawn", "/cli/terminal/spawn-background"] {
            for tok in [&p.member, &p.voice] {
                refused(terminal_gate(path, Some(tok), &params(&[("command", "bash")])));
                refused(terminal_gate(path, Some(tok), &params(&[])));
                refused(terminal_gate(path, Some(tok), &params(&[("command", "claude; bash")])));
                assert!(terminal_gate(path, Some(tok), &params(&[("command", "claude")])).is_none(), "{path}: an agent CLI");
            }
            assert!(terminal_gate(path, Some(&p.admin), &params(&[("command", "bash")])).is_none(), "{path}: an Admin");
            assert!(terminal_gate(path, Some("owner-token-is-not-a-login"), &params(&[("command", "bash")])).is_none());
        }
    }

    /// `/cli/terminal/create`: the same rule on its body's `command`.
    #[test]
    fn shell_floor_terminal_create_needs_an_admin_for_a_shell() {
        let p = people();
        let body = |command: Option<&str>| serde_json::json!({ "id": SessionId::new().to_string(), "cwd": "/tmp", "command": command }).to_string();
        for tok in [&p.member, &p.voice] {
            refused(create_gate(Some(tok), body(None).as_bytes()));
            refused(create_gate(Some(tok), body(Some("bash")).as_bytes()));
            assert!(create_gate(Some(tok), body(Some("claude")).as_bytes()).is_none(), "an agent CLI under a new id");
            refused(create_gate(Some(tok), br#"{"id":"not-a-session-id","cwd":"/tmp","command":"claude"}"#));
        }
        assert!(create_gate(Some(&p.admin), body(Some("bash")).as_bytes()).is_none(), "an Admin");
    }

    /// `/cli/terminal/write`: a Member types only into a session it opened.
    /// An Admin's shell tab is refused; the Admin types into it.
    #[test]
    fn shell_floor_a_member_cant_write_into_an_admins_shell_tab() {
        let p = people();
        let v2 = |id: &SessionId, who: &str| note_person_spawn("200 OK", &serde_json::json!({ "sessionId": id.to_string() }).to_string(), Some(who), Door::V2Spawn, true);
        let admins_tab = SessionId::new();
        record(admins_tab.clone(), SessionOrigin::PersonShellTab);
        v2(&admins_tab, "login:ada");
        let mine = SessionId::new();
        v2(&mine, "login:mo");
        let write = |tok: &str, id: &SessionId| terminal_gate("/cli/terminal/write", Some(tok), &params(&[("id", &id.to_string()), ("message", "ls")]));
        refused(write(&p.member, &admins_tab));
        refused(write(&p.voice, &admins_tab));
        assert!(write(&p.member, &mine).is_none(), "its own session");
        refused(write(&p.voice, &mine));
        assert!(write(&p.admin, &admins_tab).is_none(), "the Admin");
        refused(write(&p.member, &SessionId::new()));
        // A reattach never takes a session over.
        note_person_spawn("200 OK", &serde_json::json!({ "sessionId": admins_tab.to_string(), "reused": true }).to_string(), Some("login:mo"), Door::V2Spawn, true);
        v2(&admins_tab, "login:mo");
        refused(write(&p.member, &admins_tab));
        // The legacy terminal door and a stamped message: the same floor.
        let raw = |tok: &str, id: &SessionId| lifecycle_write_gate(Some(tok), serde_json::json!({ "id": id.to_string(), "data": "ls\r" }).to_string().as_bytes());
        refused(raw(&p.member, &admins_tab));
        assert!(raw(&p.member, &mine).is_none(), "its own terminal");
        assert!(raw(&p.admin, &admins_tab).is_none(), "the Admin");
        refused(send_message_gate(Some(&p.member), &admins_tab.to_string()));
        refused(send_message_gate(Some(&p.voice), &admins_tab.to_string()));
        assert!(send_message_gate(Some(&p.member), &mine.to_string()).is_none(), "its own session");
        assert!(send_message_gate(Some(&p.admin), &admins_tab.to_string()).is_none(), "the Admin");
        forget(&admins_tab);
        forget(&mine);
    }

    /// The grid socket's rule: a Member types into its own sessions and an
    /// agent CLI session (the Chat), never a shell someone else opened.
    #[test]
    fn shell_floor_a_member_types_into_its_chat_but_not_anothers_shell() {
        let admins_tab = SessionId::new();
        record(admins_tab.clone(), SessionOrigin::PersonShellTab);
        record_opener(admins_tab.clone(), "login:ada", Door::V2Spawn);
        assert!(!member_may_type("mo", &admins_tab, None));
        let chat = SessionId::new();
        record(chat.clone(), SessionOrigin::Agent);
        assert!(member_may_type("mo", &chat, Some("claude")), "the workspace's Chat");
        let admins_bash = SessionId::new();
        record(admins_bash.clone(), SessionOrigin::Agent);
        assert!(!member_may_type("mo", &admins_bash, Some("bash")), "a shell someone else started");
        let mine = SessionId::new();
        record(mine.clone(), SessionOrigin::PersonShellTab);
        record_opener(mine.clone(), "login:mo", Door::V2Spawn);
        assert!(member_may_type("mo", &mine, None), "its own");
        for id in [admins_tab, chat, admins_bash, mine] {
            forget(&id);
        }
    }

    /// M1: a Member can't claim someone else's session. After a restart an
    /// Admin's shell tab has its origin but no opener: a Member's create
    /// under its id is refused, and even an opener recorded by another door
    /// never makes a shell tab the Member's (only its own v2 spawn does).
    #[test]
    fn shell_floor_a_member_cant_claim_an_admins_shell_tab_after_a_restart() {
        let p = people();
        let admins_tab = SessionId::new();
        record(admins_tab.clone(), SessionOrigin::PersonShellTab);
        let create = |id: &SessionId| create_gate(Some(&p.member), serde_json::json!({ "id": id.to_string(), "cwd": "/tmp", "command": "claude" }).to_string().as_bytes());
        refused(create(&admins_tab));
        record_opener(admins_tab.clone(), "login:mo", Door::Create);
        assert!(!owns("mo", &admins_tab), "a shell tab is owned only through its own v2 spawn");
        refused(terminal_gate("/cli/terminal/write", Some(&p.member), &params(&[("id", &admins_tab.to_string()), ("message", "ls")])));
        refused(lifecycle_write_gate(Some(&p.member), serde_json::json!({ "id": admins_tab.to_string(), "data": "ls\r" }).to_string().as_bytes()));
        // A new id is fine, and only a call that created records an opener.
        let fresh = SessionId::new();
        assert!(create(&fresh).is_none(), "a new id");
        note_person_spawn("200 OK", &serde_json::json!({ "id": fresh.to_string() }).to_string(), Some("login:mo"), Door::Create, false);
        assert_eq!(opener(&fresh), None, "a call that reattached records nothing");
        // An id already recorded is refused too.
        let recorded = SessionId::new();
        record_opener(recorded.clone(), "login:ada", Door::Create);
        refused(create(&recorded));
        assert!(create_gate(Some(&p.admin), serde_json::json!({ "id": admins_tab.to_string(), "cwd": "/tmp", "command": "bash" }).to_string().as_bytes()).is_none(), "an Admin");
        for id in [admins_tab, fresh, recorded] {
            forget(&id);
        }
    }

    /// S1: a Member's agent CLI is a bare name (or exactly where K2's own
    /// path finds it): never a file by that name somewhere else.
    #[test]
    fn shell_floor_a_member_starts_an_agent_cli_only_by_its_bare_name() {
        let dir = std::env::temp_dir().join(format!("k2-floor-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("dir");
        let fake = dir.join("claude");
        std::fs::write(&fake, "#!/bin/sh\nexec /bin/sh\n").expect("fake");
        assert!(!member_may_start(Some(fake.to_str().expect("utf8")), false), "a file named claude outside K2's path");
        assert!(!member_may_start(Some("./claude"), false));
        assert!(!member_may_start(Some("claude*"), false));
        assert!(member_may_start(Some("claude"), false));
        std::fs::remove_dir_all(&dir).expect("clean");
    }

    /// S3 and M2: a Member's own terminal spawn is recorded by its
    /// `terminalId`; `/cli/agents/launch` takes the same floor as spawn.
    #[test]
    fn shell_floor_agents_launch_and_terminal_spawn_records() {
        let p = people();
        let launch = |tok: &str, kv: &[(&str, &str)]| {
            let mut all = vec![("agent", "a")];
            all.extend_from_slice(kv);
            terminal_gate("/cli/agents/launch", Some(tok), &params(&all))
        };
        refused(launch(&p.member, &[("command", "bash")]));
        refused(launch(&p.voice, &[("command", "claude; bash")]));
        assert!(launch(&p.member, &[]).is_none(), "the workspace's own agent");
        assert!(launch(&p.member, &[("command", "codex")]).is_none(), "an agent CLI");
        assert!(launch(&p.admin, &[("command", "bash")]).is_none(), "an Admin");
        let sid = SessionId::new();
        note_person_spawn("200 OK", &serde_json::json!({ "terminalId": sid.to_string() }).to_string(), Some("login:mo"), Door::TerminalSpawn, true);
        assert!(owns("mo", &sid), "its own terminal spawn");
        forget(&sid);
    }

    /// Item 5: reading, describing and disrupting a session, and the
    /// streams: a Member only on a session it may use (here: legacy ids,
    /// its own or not); listings leave the others out.
    #[test]
    fn shell_floor_a_member_cant_read_or_disrupt_anothers_shell() {
        let p = people();
        let admins = SessionId::new();
        record_opener(admins.clone(), "login:ada", Door::Create);
        let mine = SessionId::new();
        record_opener(mine.clone(), "login:mo", Door::Create);
        for path in ["/cli/terminal/get-grid", "/cli/terminal/foreground-cmd", "/cli/terminal/exists"] {
            refused(terminal_gate(path, Some(&p.member), &params(&[("id", &admins.to_string())])));
            assert!(terminal_gate(path, Some(&p.member), &params(&[("id", &mine.to_string())])).is_none(), "{path}: its own");
            assert!(terminal_gate(path, Some(&p.admin), &params(&[("id", &admins.to_string())])).is_none(), "{path}: an Admin");
        }
        for path in [
            "/cli/terminal/kill",
            "/cli/terminal/kill-foreground",
            "/cli/terminal/resize",
            "/cli/terminal/scroll",
            "/cli/terminal/set-focus",
            "/cli/terminal/pin-size",
            "/cli/sessions/v2/close",
            "/cli/sessions/v2/refresh",
        ] {
            let body = |id: &SessionId| serde_json::json!({ "id": id.to_string(), "session": id.to_string(), "agent_name": id.to_string(), "cols": 80, "rows": 24 }).to_string();
            refused(body_session_gate(path, Some(&p.member), body(&admins).as_bytes()));
            refused(body_session_gate(path, Some(&p.voice), body(&admins).as_bytes()));
            assert!(body_session_gate(path, Some(&p.member), body(&mine).as_bytes()).is_none(), "{path}: its own");
            assert!(body_session_gate(path, Some(&p.admin), body(&admins).as_bytes()).is_none(), "{path}: an Admin");
        }
        refused(body_session_gate("/cli/sessions/v2/close", Some(&p.member), br#"{"agent_name":"tab-someone-elses"}"#));
        refused(stream_gate(Some(&p.member), &admins.to_string()));
        assert!(stream_gate(Some(&p.member), &mine.to_string()).is_none(), "its own stream");
        assert!(stream_gate(Some(&p.admin), &admins.to_string()).is_none(), "an Admin");
        // Listings: the others' terminals are left out for a Member only.
        let list = serde_json::json!([{ "terminalId": admins.to_string(), "cwd": "/w", "command": "zsh" }, { "terminalId": mine.to_string(), "cwd": "/w", "command": "claude" }]).to_string();
        let shown = |tok: &str| {
            let r = filter_listing("/cli/terminal/list-running", Some(tok), crate::cli_response::CliResponse::ok_json(list.clone()));
            serde_json::from_str::<serde_json::Value>(&r.body).expect("json").as_array().expect("array").len()
        };
        assert_eq!(shown(&p.member), 1, "its own only");
        assert_eq!(shown(&p.admin), 2, "an Admin sees both");
        let looked = crate::cli_response::CliResponse::ok_json(
            serde_json::json!({ "agentName": "tab-x", "sessionId": admins.to_string(), "sessionAlive": true, "isV2": true }).to_string(),
        );
        let r = filter_listing("/cli/sessions/lookup-by-agent", Some(&p.member), looked);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
        assert_eq!((v["sessionId"].clone(), v["sessionAlive"].clone()), (serde_json::Value::Null, serde_json::json!(false)), "{v}");
        // Compose history: only its own lines.
        let hist = serde_json::json!({ "items": [{ "id": "1", "body": "secret", "author": "ada", "created_at": 1 }, { "id": "2", "body": "hi", "author": "mo", "created_at": 2 }] }).to_string();
        let v: serde_json::Value = serde_json::from_str(&filter_compose_history(hist, "mo")).expect("json");
        assert_eq!(v["items"].as_array().expect("items").len(), 1, "{v}");
        assert_eq!(v["items"][0]["author"], "mo", "{v}");
        forget(&admins);
        forget(&mine);
    }

    /// N1: each body route is checked on the key it acts on, and a body
    /// whose keys name different sessions is refused (a decoy id never
    /// opens another person's tab).
    #[test]
    fn shell_floor_body_routes_check_the_key_they_act_on() {
        let p = people();
        let mine = SessionId::new();
        record_opener(mine.clone(), "login:mo", Door::Create);
        let admins = SessionId::new();
        record_opener(admins.clone(), "login:ada", Door::Create);
        let gate = |path: &str, body: serde_json::Value| body_session_gate(path, Some(&p.member), body.to_string().as_bytes());
        // close/refresh act on agent_name: a decoy id of its own is refused.
        for path in ["/cli/sessions/v2/close", "/cli/sessions/v2/refresh"] {
            refused(gate(path, serde_json::json!({ "id": mine.to_string(), "agent_name": "tab-someone-elses", "force": true })));
            refused(gate(path, serde_json::json!({ "agent_name": "tab-someone-elses" })));
            refused(gate(path, serde_json::json!({ "id": mine.to_string() })));
        }
        // pin-size acts on session: a decoy id is refused, its own session passes.
        refused(gate("/cli/terminal/pin-size", serde_json::json!({ "id": mine.to_string(), "session": admins.to_string(), "cols": 40 })));
        assert!(gate("/cli/terminal/pin-size", serde_json::json!({ "session": mine.to_string(), "cols": 40 })).is_none(), "its own");
        refused(gate("/cli/terminal/pin-size", serde_json::json!({ "id": mine.to_string(), "cols": 40 })));
        // The id routes: their own body passes, a mismatched second key is refused.
        assert!(gate("/cli/terminal/kill", serde_json::json!({ "id": mine.to_string() })).is_none());
        refused(gate("/cli/terminal/kill", serde_json::json!({ "id": mine.to_string(), "session": admins.to_string() })));
        forget(&mine);
        forget(&admins);
    }

    /// N2 (terminal spawn) and N3 (resize, label): a Member never names a
    /// `terminal-…` key, and resize/label check every key they name.
    #[test]
    fn shell_floor_caller_keys_and_resize_label() {
        let p = people();
        refused(terminal_gate("/cli/terminal/spawn", Some(&p.member), &params(&[("command", "claude"), ("agent", "terminal-0123abcd")])));
        assert!(terminal_gate("/cli/terminal/spawn", Some(&p.member), &params(&[("command", "claude"), ("agent", "helper")])).is_none());
        assert!(terminal_gate("/cli/terminal/spawn", Some(&p.admin), &params(&[("command", "bash"), ("agent", "terminal-0123abcd")])).is_none());
        let mine = SessionId::new();
        record_opener(mine.clone(), "login:mo", Door::Create);
        let admins = SessionId::new();
        record_opener(admins.clone(), "login:ada", Door::Create);
        for path in ["/cli/sessions/resize", "/cli/sessions/label"] {
            refused(terminal_gate(path, Some(&p.member), &params(&[("id", &admins.to_string())])));
            refused(terminal_gate(path, Some(&p.member), &params(&[("session", &admins.to_string())])));
            refused(terminal_gate(path, Some(&p.member), &params(&[("id", &mine.to_string()), ("session", &admins.to_string())])));
            assert!(terminal_gate(path, Some(&p.member), &params(&[("id", &mine.to_string())])).is_none(), "{path}: its own");
            assert!(terminal_gate(path, Some(&p.admin), &params(&[("id", &admins.to_string())])).is_none(), "{path}: an Admin");
        }
        forget(&mine);
        forget(&admins);
    }

    /// N3: the session events a Member sees, and the two more listings.
    #[test]
    fn shell_floor_events_and_more_listings_leave_others_out() {
        use crate::session_events::SessionEvent;
        let p = people();
        let admins = SessionId::new();
        record_opener(admins.clone(), "login:ada", Door::Create);
        let mine = SessionId::new();
        record_opener(mine.clone(), "login:mo", Door::Create);
        let added = |sid: &SessionId, key: &str| SessionEvent::SessionAdded {
            workspace_path: "/w".into(),
            pane_group_id: None,
            agent_name: key.into(),
            command: None,
            args: Vec::new(),
            session_id: sid.to_string(),
            is_v2: true,
            sandbox_backend: None,
            label: None,
            label_locked: false,
        };
        let removed = |key: &str| SessionEvent::SessionRemoved { workspace_path: "/w".into(), pane_group_id: None, agent_name: key.into() };
        let mut hidden = std::collections::HashSet::new();
        assert!(!member_may_see_event("mo", &added(&admins, "tab-a"), &mut hidden), "another person's session");
        assert!(member_may_see_event("mo", &added(&mine, "tab-m"), &mut hidden), "its own");
        assert!(!member_may_see_event("mo", &removed("tab-a"), &mut hidden), "the hidden one's removal");
        assert!(member_may_see_event("mo", &removed("tab-m"), &mut hidden), "its own removal");
        let renamed = SessionEvent::SessionRenamed { workspace_path: "/w".into(), pane_group_id: Some("no-such-pane".into()), title: "secret".into() };
        assert!(!member_may_see_event("mo", &renamed, &mut hidden), "a title of a session it may not use");
        // Activity and status frames of the hidden session stay out too.
        let added_again = added(&admins, "tab-a2");
        assert!(!member_may_see_event("mo", &added_again, &mut hidden));
        let activity = |key: &str| SessionEvent::SessionActivityChanged {
            workspace_path: "/w".into(),
            agent_name: key.into(),
            pane_group_id: None,
            status: "working".into(),
        };
        let status = |sid: &SessionId| SessionEvent::AgentStatusChanged {
            pane_id: sid.to_string(),
            tab_id: "t".into(),
            status: "start".into(),
            workspace_path: None,
        };
        assert!(!member_may_see_event("mo", &activity("tab-a2"), &mut hidden), "another's activity");
        assert!(!member_may_see_event("mo", &status(&admins), &mut hidden), "another's status");
        assert!(member_may_see_event("mo", &activity("tab-m"), &mut hidden), "its own activity");
        assert!(member_may_see_event("mo", &status(&mine), &mut hidden), "its own status");
        // The companion list and agents/running: the others are left out.
        let list = serde_json::json!([{ "terminalId": admins.to_string() }, { "terminalId": mine.to_string() }]).to_string();
        for path in ["/cli/companion/sessions", "/cli/agents/running"] {
            let r = filter_listing(path, Some(&p.member), crate::cli_response::CliResponse::ok_json(list.clone()));
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v.as_array().expect("array").len(), 1, "{path}: {v}");
            let r = filter_listing(path, Some(&p.admin), crate::cli_response::CliResponse::ok_json(list.clone()));
            let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
            assert_eq!(v.as_array().expect("array").len(), 2, "{path}: an Admin sees both");
        }
        forget(&admins);
        forget(&mine);
    }

    /// `/cli/workspace/msg` for a login below Admin: `command` is a composer
    /// command only, from either token the request carries; a delivery run
    /// for it types only where it may.
    #[test]
    fn shell_floor_workspace_msg_command_and_delivery() {
        let p = people();
        let mut q = params(&[("command", "echo x")]);
        refused(workspace_msg_floor(&[Some(p.member.as_str())], &mut q).err());
        let mut q = params(&[("command", "echo x")]);
        refused(workspace_msg_floor(&[Some("not-a-login"), Some(p.member.as_str())], &mut q).err());
        let mut q = params(&[("command", "Compact")]);
        assert_eq!(workspace_msg_floor(&[Some(p.member.as_str())], &mut q).ok().flatten().as_deref(), Some("mo"));
        assert_eq!(q.get("command").map(String::as_str), Some("/compact"));
        let mut q = params(&[("command", "echo x")]);
        assert_eq!(workspace_msg_floor(&[Some(p.admin.as_str())], &mut q).ok().flatten(), None, "an Admin");
        assert_eq!(q.get("command").map(String::as_str), Some("echo x"), "an Admin's command is untouched");

        let admins = SessionId::new();
        record_opener(admins.clone(), "login:ada", Door::Create);
        assert!(member_may_deliver(&admins, Some("bash")), "outside a Member's delivery");
        with_member_delivery(Some("mo".to_string()), || {
            assert!(!member_may_deliver(&admins, Some("bash")), "another person's shell");
            assert!(member_may_deliver(&admins, Some("claude")), "an agent session");
        });
        assert!(member_may_deliver(&admins, Some("bash")), "cleared after");
        forget(&admins);
    }

    /// The legacy terminal writer refuses a login below Admin before it
    /// looks the terminal up; for no login it answers as before.
    #[test]
    fn shell_floor_the_legacy_writer_refuses_a_member() {
        let id = SessionId::new().to_string();
        let mgr = k2_core::terminal::shared();
        let refused = with_member_delivery(Some("mo".to_string()), || mgr.lock().write(&id, "x"));
        assert!(refused.as_ref().is_err_and(|e| e.contains("may not type")), "{refused:?}");
        let missing = mgr.lock().write(&id, "x");
        assert!(missing.as_ref().is_err_and(|e| e.contains("not found")), "{missing:?}");
    }

    /// The Cursor editor's launcher isn't an agent tab.
    #[test]
    fn shell_floor_cursor_is_not_an_agent_tab() {
        assert!(!member_may_start(Some("cursor"), false));
        assert!(member_may_start(Some("cursor-agent"), false));
    }
}
