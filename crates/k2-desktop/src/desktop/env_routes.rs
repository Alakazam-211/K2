//! `POST /cli/desktop/env {release?, desktop?}` (prd-linux-virtual-desktop-v1
//! L8, §3.9): an agent's own desktop to put windows on.
//!
//! - **Its own gate** (LD-19), checked ahead of the people-only refusal
//!   every other Desktop route gives an agent: an agent passport, the
//!   Owner's `virtual` switch, and its workspace's "Allow a virtual desktop"
//!   (0301). People, App passes and API keys get `desktop_env_agents_only`.
//!   A terminal the daemon spawned for an agent counts as that agent
//!   whatever program it runs: the passport names the agent its session
//!   was spawned under (`passport_agent`, 0.46.18). A person's own shell
//!   tab is still refused.
//! - **Always the caller's own desktop** (LD-33, LD-34):
//!   `virtual:<its workspace id>`, from the passport. A sidecar carries its
//!   workspace's passport, so it resolves to the same desktop (LD-39).
//!   Naming any other desktop is `not_your_desktop`. Created, started (at
//!   1280×720) or woken as needed; safe to repeat (LD-32).
//! - **One holder at a time** (LD-29, LD-25): each call takes or renews a
//!   30-minute hold for the calling session's address (`scientist`,
//!   `scientist/helper`); another session of the workspace is refused with
//!   who and until when (`desktop_in_use`). `{"release": true}` drops it
//!   (also with the switch off).
//! - **What to use**: `DISPLAY`, `XAUTHORITY` and `K2_DESKTOP_PROFILE` (the
//!   desktop's own browser profile folder, LD-31: never shared or copied).
//! - **Audit**: the start or wake it asked for, and every hold taken,
//!   renewed, released or refused, with the session's address.

use std::collections::HashMap;
use std::sync::RwLock;

use k2_core::desktop::audit::{self, AuditLine, Event};
use k2_core::desktop::store;
use k2_core::desktop::virtual_desktop::{self as vd, Asker, State};
use serde_json::{json, Map, Value};

use super::routes::{audit_first, body_json, linux_here, linux_only, ok, refuse, refuse_with, str_field, Req};
use super::virtual_desktop::{manager, StartError};
use super::virtual_routes::{hold_name, setting_up};
use k2_daemon_ctx::CliResponse;
use crate::caller::Who;
use crate::host::SessionPrincipal;
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

pub const ROUTE: &str = "/cli/desktop/env";

// ── the calling session's address ────────────────────────────────────

static ADDRESSES_FOR_TEST: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// Tests: session id → address, until the guard drops.
pub fn addresses_for_test(m: HashMap<String, String>) -> AddressGuard {
    *ADDRESSES_FOR_TEST.write().unwrap_or_else(|p| p.into_inner()) = Some(m);
    AddressGuard
}

pub struct AddressGuard;

impl Drop for AddressGuard {
    fn drop(&mut self) {
        *ADDRESSES_FOR_TEST.write().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

/// The session's K2 address: `<workspace>` for its main session,
/// `<workspace>/<sidecar>` for a sidecar (the rules of `k2 whoami`).
fn address(project_id: &str, session_id: &str) -> String {
    if let Some(m) = ADDRESSES_FOR_TEST.read().unwrap_or_else(|p| p.into_inner()).as_ref() {
        if let Some(a) = m.get(session_id) {
            return a.clone();
        }
    }
    crate::host::current()
        .sidecar_thread_addr(project_id, session_id)
        .unwrap_or_else(|| crate::caller::ws_handle(project_id))
}

/// The holder for a person or an agent to read: its name, and its address
/// when that says more (`alpha (helper), address alpha/helper`).
fn holder_words(by: &str) -> String {
    let name = hold_name(by);
    if name == by {
        name
    } else {
        format!("{name}, address {by}")
    }
}

/// When a hold ends, in plain words: this server's clock time and how long
/// from now (`13:46 (in 30 min)`), never a Unix time.
fn until_words(until: i64, now: i64) -> String {
    let mins = ((until - now).max(0) + 59) / 60;
    let at = chrono::DateTime::from_timestamp(until, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
    format!("{at} (in {mins} min)")
}

// ── an agent's own terminal (0.46.18) ────────────────────────────────

static SPAWNS_FOR_TEST: RwLock<Option<HashMap<String, String>>> = RwLock::new(None);

/// Tests: session id → the name its live session was spawned under, until
/// the guard drops.
pub fn spawns_for_test(m: HashMap<String, String>) -> SpawnGuard {
    *SPAWNS_FOR_TEST.write().unwrap_or_else(|p| p.into_inner()) = Some(m);
    SpawnGuard
}

pub struct SpawnGuard;

impl Drop for SpawnGuard {
    fn drop(&mut self) {
        *SPAWNS_FOR_TEST.write().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

/// The name the live session `session_id` was spawned under (its session
/// map key: `tab-<id>` for a person's tab, the agent's name for a terminal
/// the daemon spawned for an agent).
fn spawn_name(session_id: &str) -> Option<String> {
    if let Some(m) = SPAWNS_FOR_TEST.read().unwrap_or_else(|p| p.into_inner()).as_ref() {
        return m.get(session_id).cloned();
    }
    k2_core::session::SessionId::parse(session_id)
        .and_then(|id| crate::host::current().agent_name_for_session_id(&id))
}

/// Does a session's spawn name name an agent? Not a person's own tab
/// (`tab-*`), a terminal spawned with no agent named (`terminal-<8 hex>`),
/// a remote-session shell, a `/v1` host session, or a bare id other than
/// the workspace's own (its canonical slot).
///
/// This is a deny-list of name shapes, so it fails open for a session kind
/// nobody listed (review C1, review-app-runtime-fixes-0.46.18). The test
/// `every_session_name_prefix_k2_generates_is_classified` scans the spawn
/// code for generated prefixes and fails on one it doesn't know.
// TODO(session-origin): when sessions carry their origin (the Agent vs
// Shell classification by origin, in flight), decide from the spawn's own
// flag ("spawned for agent X") instead of the name's shape, and drop this.
pub(crate) fn names_an_agent(name: &str, project_id: &str) -> bool {
    use k2_core::workspace_session_handles as h;
    let unnamed_terminal = name.strip_prefix("terminal-").is_some_and(|r| r.len() == 8 && r.bytes().all(|b| b.is_ascii_hexdigit()));
    !name.trim().is_empty()
        && !h::is_tab_agent_name(name)
        && !h::is_api_agent_name(name)
        && !h::is_remote_shell_agent_name(name)
        && !unnamed_terminal
        && (!h::is_uuid_shape(name) || h::is_canonical_agent_name(name, project_id))
}

/// The agent a passport was minted for, read from the passport itself, not
/// from the program its session runs (0.46.18 field report: a shell the
/// daemon spawned for an agent, `k2 terminal spawn --agent <name>`, was
/// refused as a person's shell). It names an agent when the passport is for
/// this workspace, its agent is the name its session was spawned under,
/// and that name is an agent's ([`names_an_agent`]). A person's own shell
/// tab (`tab-*`, the passport naming the workspace) names none.
pub(crate) fn passport_agent(project_id: &str, principal: Option<&SessionPrincipal>, spawned_as: Option<&str>) -> Option<String> {
    let (p, name) = (principal?, spawned_as?);
    (p.workspace_uuid == project_id && p.agent_address == name && names_an_agent(name, project_id)).then(|| name.to_string())
}

/// A K2 terminal's passport that a daemon spawn minted for an agent.
fn shell_is_an_agents(project_id: &str, session_id: &str) -> bool {
    let principal = crate::host::current().session_principal(session_id);
    passport_agent(project_id, principal.as_ref(), spawn_name(session_id).as_deref()).is_some()
}

fn agents_only() -> CliResponse {
    refuse(
        403,
        "desktop_env_agents_only",
        concat!(cli_name!(), " desktop env is for agents: it gives an agent DISPLAY and XAUTHORITY for a desktop of its own. People open a Desktop tab, or run ", cli_name!(), " desktop start."),
    )
}

fn line(event: Event, id: &str, addr: &str, outcome: &str) -> AuditLine {
    AuditLine::new(event, id, &format!("agent:{addr}")).role("agent").ingress("cell").outcome(outcome)
}

fn log_line(l: &AuditLine) {
    if let Err(e) = audit::write(l) {
        k2_core::log_debug!("[desktop] audit write failed ({}): {e}", l.event.as_str());
    }
}

/// `POST /cli/desktop/env` (the method is already checked).
pub fn handle(who: &Who, req: &Req<'_>) -> CliResponse {
    let (project_id, session_id) = match who {
        Who::Agent { project_id, session_id } => (project_id.as_str(), session_id.as_str()),
        // A terminal the daemon spawned for an agent, with that agent's
        // passport: that agent (whatever program it runs).
        Who::Shell { project_id, session_id } if shell_is_an_agents(project_id, session_id) => (project_id.as_str(), session_id.as_str()),
        Who::Invalid => return CliResponse::forbidden(),
        _ => return agents_only(),
    };
    if !linux_here() {
        return linux_only();
    }
    let body = match body_json(req.body) {
        Ok(b) => b,
        Err(r) => return r,
    };
    let Some(id) = vd::agent_desktop(project_id) else {
        return refuse(404, "workspace_not_found", "your workspace is not registered");
    };
    if let Some(asked) = str_field(&body, "desktop") {
        if asked != id {
            return refuse(
                403,
                "not_your_desktop",
                format!("{CLI_NAME} desktop env gives you your own workspace's desktop ({id}) and no other: run it without --desktop"),
            );
        }
    }
    let addr = address(project_id, session_id);
    let m = manager();
    if body.get("release").and_then(Value::as_bool) == Some(true) {
        let released = m.release(&id, &addr);
        if released {
            log_line(&line(Event::AgentHold, &id, &addr, "released"));
        }
        return ok(json!({"ok": true, "desktop": id, "released": released}));
    }

    let (name, allowed) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let name = store::desktop_workspace(&conn, &id).map(|(_, n)| n);
        (name, store::agents_can_use_desktop(&conn, project_id))
    };
    let Some(name) = name else {
        return refuse(404, "workspace_not_found", "your workspace is not registered");
    };
    match store::is_enabled(vd::VIRTUAL) {
        Ok(true) => {}
        Ok(false) => {
            return refuse(403, "desktop_off", concat!("Virtual desktops are off on this server: the owner turns them on (Settings → Remote Desktop, or ", cli_name!(), " desktop enable outside ", product_name!(), ")."))
        }
        Err(e) => return refuse(500, "store_error", e),
    }
    if !allowed {
        return refuse(
            403,
            "desktop_switch_off",
            format!("{name}'s \"Allow a virtual desktop\" switch is off: an Owner or Admin turns it on (Settings → Workspaces / Agents → {name} → Permissions → Desktop, or {CLI_NAME} desktop allow on --workspace {name})."),
        );
    }
    if setting_up() {
        return refuse(409, "setting_up", "The desktop packages are being installed on this server: try again when that ends.");
    }

    // One holder at a time (LD-29): refuse before waking anything.
    let now = m.now();
    let prior = m.status(&id).hold;
    if let Some(h) = prior.as_ref().filter(|h| h.by != addr && h.until > now) {
        log_line(&line(Event::AgentHold, &id, &addr, "refused_in_use"));
        let holder = hold_name(&h.by);
        return refuse_with(
            403,
            "desktop_in_use",
            format!(
                "{} is using {name}'s desktop until {}. It frees when that session runs {CLI_NAME} desktop env --release or the hold ends.",
                holder_words(&h.by),
                until_words(h.until, now)
            ),
            json!({"holder": {"by": h.by, "name": holder, "until": h.until}}),
        );
    }
    let renewed = prior.as_ref().is_some_and(|h| h.by == addr && h.until > now);
    if let Err(r) = audit_first(&line(Event::AgentHold, &id, &addr, if renewed { "renewed" } else { "taken" })) {
        return r;
    }
    let hold = match m.hold(&id, &addr) {
        Ok(h) => h,
        Err(h) => {
            return refuse_with(
                403,
                "desktop_in_use",
                format!("{} is using {name}'s desktop until {}.", holder_words(&h.by), until_words(h.until, m.now())),
                json!({"holder": {"by": h.by, "name": hold_name(&h.by), "until": h.until}}),
            )
        }
    };

    // Start a closed desktop (1280×720), wake an asleep one, or return it.
    let started_by_agent = match m.state(&id) {
        State::Closed => Some(Event::DesktopStart),
        State::Asleep => Some(Event::DesktopWake),
        _ => None,
    };
    if let Some(ev) = started_by_agent {
        if let Err(r) = audit_first(&line(ev, &id, &addr, "agent")) {
            m.release(&id, &addr);
            return r;
        }
    }
    if let Err(e) = m.start(&id, Asker::Agent, None) {
        m.release(&id, &addr);
        let extra = match &e {
            StartError::TooMany { closable } => json!({"closable": closable}),
            StartError::NotSetUp { missing, manual } => json!({"missing": missing, "manual": manual}),
            StartError::Failed(d) => json!({"detail": d}),
            _ => json!({}),
        };
        let mut hint = e.hint(&m.limits());
        if matches!(e, StartError::NotSetUp { .. }) {
            hint.push_str(" Setting it up is the Owner's: ask your person.");
        }
        return refuse_with(e.status(), e.code(), hint, extra);
    }
    let profile = match m.profile_dir(&id) {
        Ok(p) => p.display().to_string(),
        Err(e) => return refuse(500, "profile_failed", format!("{PRODUCT_NAME} couldn't make the desktop's browser profile folder: {e}")),
    };
    let st = m.status(&id);
    let screen: HashMap<String, String> = m.screen_env(&id).unwrap_or_default().into_iter().collect();
    let display = screen.get("DISPLAY").cloned();
    let xauthority = screen.get("XAUTHORITY").cloned();
    let mut env = Map::new();
    if let (Some(d), Some(x)) = (&display, &xauthority) {
        env.insert("DISPLAY".into(), json!(d));
        env.insert("XAUTHORITY".into(), json!(x));
        env.insert("K2_DESKTOP_PROFILE".into(), json!(profile));
    }
    ok(json!({
        "ok": true,
        "desktop": id,
        "name": name,
        "state": st.wire_state(),
        "message": st.message(),
        "display": display,
        "xauthority": xauthority,
        "profile": profile,
        "env": env,
        "hold": {"by": hold.by, "until": hold.until},
        "holdFor": vd::HOLD_FOR,
        "label": vd::SEPARATE_LABEL,
    }))
}

#[cfg(test)]
#[path = "env_routes_tests.rs"]
mod tests;
