//! The K5 Admin Agent, daemon side (prd-k5-admin-agent-v3). The rules live
//! in [`k2_core::admin_agent`]; this module holds what needs the daemon:
//!
//! - [`AdminAgentCaller`]: the one value the new caller types carry
//!   (`Caller::AdminAgent`, `Answerer::AdminAgent`, C-4.1). Its fields are
//!   private, so the only way to make one is [`identify`], which runs every
//!   identity rule first (C-8, C-3.4) and counts each one it makes
//!   ([`constructed`]; the off-state walk asserts 0).
//! - [`gate`]: the first thing every new route runs. In this build the
//!   rules the switch needs aren't present ([`k2_core::admin_agent::prereqs`]),
//!   so every route refuses there (409 `admin_agents_not_available`),
//!   before any other read or write (§4.17 L-1, L-3).
//! - [`routes`]: the people's routes (the server switch, one agent's
//!   switch, the list), Owner only, with this computer's owner check.
//! - [`check`]: the direction-bound owner check and the turn-on throttle.

pub mod act;
pub mod check;
pub mod notice;
pub mod ordinary;
pub mod provenance;
pub mod routes;
pub mod setup;
pub mod ticket;

/// A workspace's name as people see it (its name, else its handle).
pub(crate) fn name_of(ws: &str) -> String {
    let name = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row("SELECT name FROM projects WHERE id = ?1", [ws], |r| r.get::<_, String>(0)).ok()
    };
    name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| crate::permission::present::workspace_handle(ws))
}

#[cfg(not(test))]
use std::sync::atomic::{AtomicUsize, Ordering};

use k2_core::admin_agent::{self as core, codes};
use serde_json::json;

use crate::cli_response::CliResponse;
use crate::routes::dispatcher::Ingress;
use crate::sidecar_routes::Caller;

/// How many [`AdminAgentCaller`]s this process has made (per test thread
/// in tests, so tests side by side don't see each other's).
#[cfg(not(test))]
static CONSTRUCTED: AtomicUsize = AtomicUsize::new(0);
#[cfg(test)]
thread_local! {
    static CONSTRUCTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// An admin agent's live main session, after every identity rule passed.
/// The fields are private: [`identify`] is the only constructor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminAgentCaller {
    workspace_id: String,
    session_id: String,
}

impl AdminAgentCaller {
    /// The admin agent's workspace id (the self and other-admin checks
    /// match by it, C-8).
    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    /// Its live main session.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The audit and stamp form.
    pub fn stamp(&self) -> String {
        format!("admin-agent:{}", self.workspace_id)
    }

    /// Its name as people see it (the workspace's name, else its handle).
    pub fn display_name(&self) -> String {
        name_of(&self.workspace_id)
    }

    /// Tests: an admin-agent caller without a live session (the identity
    /// rules have their own tests).
    #[cfg(test)]
    pub(crate) fn for_tests(workspace_id: &str, session_id: &str) -> Self {
        Self::mint(workspace_id.to_string(), session_id.to_string())
    }

    fn mint(workspace_id: String, session_id: String) -> Self {
        #[cfg(not(test))]
        CONSTRUCTED.fetch_add(1, Ordering::SeqCst);
        #[cfg(test)]
        CONSTRUCTED.with(|c| c.set(c.get() + 1));
        AdminAgentCaller { workspace_id, session_id }
    }
}

/// How many admin-agent callers this process has made (the off-state walk
/// asserts it stays 0).
pub fn constructed() -> usize {
    #[cfg(not(test))]
    {
        CONSTRUCTED.load(Ordering::SeqCst)
    }
    #[cfg(test)]
    {
        CONSTRUCTED.with(std::cell::Cell::get)
    }
}

/// What a card's writer answers an admin agent it never runs for (C-4.3).
pub(crate) fn person_only_applied() -> crate::permission::actions::Applied {
    crate::permission::actions::Applied::Refused {
        code: codes::PERSON_ONLY.into(),
        message: "a person answers this card; an admin agent can't".into(),
    }
}

/// An admin agent as the vault sees it: an agent of its own workspace with
/// no server-wide vault reach, never a person (C-4.3).
pub(crate) fn vault_caller(a: &AdminAgentCaller) -> crate::vault::actor::VaultCaller {
    crate::vault::actor::VaultCaller {
        actor: k2_vault::Actor::Agent(k2_vault::AgentActor {
            workspace_id: a.workspace_id.clone(),
            session_id: Some(a.session_id.clone()),
            shell: false,
            vault_manage: false,
        }),
        channel: crate::vault::actor::Channel::Plain,
        session_id: Some(a.session_id.clone()),
    }
}

/// A refusal from the admin-agent paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    /// `None`: today's codeless 403 (a passport that isn't an admin
    /// agent's live main session learns nothing more).
    pub code: Option<&'static str>,
    pub hint: String,
}

impl Refusal {
    pub fn new(status: u16, code: &'static str, hint: impl Into<String>) -> Self {
        Refusal { status, code: Some(code), hint: hint.into() }
    }

    /// Today's codeless 403.
    pub fn codeless() -> Self {
        Refusal { status: 403, code: None, hint: String::new() }
    }

    pub fn response(&self) -> CliResponse {
        match self.code {
            None => CliResponse::forbidden(),
            Some(code) => CliResponse {
                status: status_line(self.status),
                content_type: "application/json",
                body: json!({ "ok": false, "error": { "code": code, "hint": self.hint } }).to_string(),
            },
        }
    }
}

pub(crate) fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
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

/// The refusal while the rules the switch needs aren't in this build.
pub fn not_available() -> Refusal {
    Refusal::new(409, codes::NOT_AVAILABLE, core::NOT_AVAILABLE_HINT)
}

/// The refusal while the server switch is off.
pub fn off() -> Refusal {
    Refusal::new(409, codes::OFF, format!("{} Admin Agents are off on this server.", k2_core::brand::PRODUCT_NAME))
}

/// The first check of every new route: the rules are in this build, and
/// (`need_server_on`) the server switch reads on. Reads nothing else.
pub fn gate(need_server_on: bool) -> Result<(), Refusal> {
    if !core::prereqs::met() {
        return Err(not_available());
    }
    if need_server_on && !core::server_on() {
        return Err(off());
    }
    Ok(())
}

/// Can this box fence an agent's sessions (Linux with Landlock, G1)?
pub fn box_can_fence() -> bool {
    #[cfg(test)]
    if let Some(v) = fence_box::get() {
        return v;
    }
    cfg!(target_os = "linux") && k2_core::agent_fence::landlock_abi().is_ok()
}

/// Tests: read this box as able to fence (or not) on this thread.
#[cfg(test)]
pub(crate) mod fence_box {
    use std::cell::Cell;

    thread_local! {
        static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    }

    pub fn get() -> Option<bool> {
        FORCED.with(Cell::get)
    }

    pub struct Guard(Option<bool>);

    impl Drop for Guard {
        fn drop(&mut self) {
            FORCED.with(|f| f.set(self.0));
        }
    }

    pub fn set(on: bool) -> Guard {
        Guard(FORCED.with(|f| f.replace(Some(on))))
    }
}

/// Does this box give each agent its own identity (a passport bound to
/// its agent's cgroup)?
fn box_has_identity() -> bool {
    #[cfg(test)]
    if let Some(v) = identity_box::get() {
        return v;
    }
    k2_core::agent_cgroup::availability().is_ok()
}

/// Tests: read this box as giving agents an identity (or not) on this thread.
#[cfg(test)]
pub(crate) mod identity_box {
    use std::cell::Cell;

    thread_local! {
        static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    }

    pub fn get() -> Option<bool> {
        FORCED.with(Cell::get)
    }

    pub struct Guard(Option<bool>);

    impl Drop for Guard {
        fn drop(&mut self) {
            FORCED.with(|f| f.set(self.0));
        }
    }

    pub fn set(on: bool) -> Guard {
        Guard(FORCED.with(|f| f.replace(Some(on))))
    }
}

/// The text a computer that can't fence answers.
pub const CANT_FENCE_HINT: &str = "an admin agent runs fenced, so the owner's keys are out of its reach, and this computer can't fence an agent's folders yet (Linux with Landlock can): no agent here can be an admin agent";

/// The fence rule for an admin agent `ws` whose live main session is
/// `session` (C-3.1, C-3.4; the Steward, 12-04: always): this box can
/// fence, its fence is on, and that session itself started fenced.
pub fn fence_refusal(ws: &str, session: Option<&k2_core::session::SessionId>) -> Option<Refusal> {
    if !box_can_fence() {
        return Some(Refusal::new(409, codes::CANT_FENCE, CANT_FENCE_HINT));
    }
    if !crate::agent_isolation::is_fenced(ws) {
        return Some(Refusal::new(
            409,
            codes::NEEDS_FENCE,
            "this server can fence agents, so an admin agent must be fenced first (Settings → Workspaces / Agents → <agent> → Permissions → Folder fence)",
        ));
    }
    match session {
        Some(sid) if !crate::session_fence::started_fenced(sid) => Some(Refusal::new(
            409,
            codes::SESSION_UNFENCED,
            "its running chat started before its fence went on: refresh its chat so the new session starts fenced",
        )),
        _ => None,
    }
}

/// The identity rules of every admin-agent verb (C-8, C-3.4, §4.13):
/// the rules are present and the server switch is on (read first, before
/// anything else); an agent passport (never the owner token, a login, a
/// shell tab, an API cell, a sandbox); not over the tunnel; its workspace's
/// live main session (a live `map_key` that is the pinned chat's); the
/// agent's own switch on; bound to its identity where the box has one;
/// fenced where the box can fence. Only then is an [`AdminAgentCaller`] made.
pub fn identify(caller: &Caller, ingress: Ingress) -> Result<AdminAgentCaller, Refusal> {
    gate(true)?;
    let a = match caller {
        Caller::Agent(a) => a,
        Caller::Owner
        | Caller::Login { .. }
        | Caller::Shell { .. }
        | Caller::AdminAgent(_)
        | Caller::WrongCredential
        | Caller::Invalid => return Err(Refusal::codeless()),
    };
    if ingress != Ingress::Loopback || a.sandboxed {
        return Err(Refusal::codeless());
    }
    let ws = a.project_id.trim();
    let main = crate::canonical_session::canonical_key_for(ws);
    if ws.is_empty() || a.map_key.as_deref() != Some(main.as_str()) {
        return Err(Refusal::codeless());
    }
    let Some(session) = crate::v2_session_map::lookup_by_agent_name(&main) else {
        return Err(Refusal::codeless());
    };
    if !core::actor_is_admin(ws) {
        return Err(Refusal::codeless());
    }
    let sid = session.session_id;
    if box_has_identity() && crate::session_token::bound_agent_of_session(&sid.to_string()).as_deref() != Some(ws) {
        return Err(Refusal::new(
            403,
            codes::NEEDS_IDENTITY,
            "this agent's session isn't bound to its own identity on this server: refresh its chat",
        ));
    }
    if let Some(r) = fence_refusal(ws, Some(&sid)) {
        return Err(r);
    }
    Ok(AdminAgentCaller::mint(ws.to_string(), sid.to_string()))
}

/// Who a target is to admin agent `me` (by workspace id, then path
/// containment both ways, C-8.3).
pub fn target_of(me: &AdminAgentCaller, target_id: &str) -> core::Target {
    let target_id = target_id.trim();
    if target_id == me.workspace_id() {
        return core::Target::Itself;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let path_of = |id: &str| conn.query_row("SELECT path FROM projects WHERE id = ?1", [id], |r| r.get::<_, String>(0)).ok();
    match (path_of(me.workspace_id()), path_of(target_id)) {
        (Some(a), Some(t)) if core::same_or_nested(std::path::Path::new(&a), std::path::Path::new(&t)) => core::Target::Itself,
        // A target K2 can't place is never a managed agent.
        (_, None) => core::Target::AdminAgent,
        _ if core::target_is_admin_with(&conn, target_id) => core::Target::AdminAgent,
        _ => core::Target::Managed,
    }
}

/// 403 `target_is_admin_agent` (C-5.3).
pub fn target_is_admin_refusal() -> CliResponse {
    Refusal::new(
        403,
        codes::TARGET_IS_ADMIN,
        format!("that agent is a {} Admin Agent (or this agent itself): admin agents never act on admin agents; a person does it", k2_core::brand::PRODUCT_NAME),
    )
    .response()
}

#[cfg(test)]
mod caller_scan_tests;
#[cfg(test)]
mod fixture_tests;
#[cfg(test)]
mod linux_proof_tests;
#[cfg(test)]
mod ordinary_tests;
#[cfg(test)]
mod switch_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod walk_tests;
