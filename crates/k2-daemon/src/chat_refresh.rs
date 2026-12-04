//! `POST /cli/agent/refresh` (0.46.8, Rosson 2026-11-03): `k2 agent refresh`
//! starts a new pinned chat on the SAME harness, carrying on from the old one.
//! A long chat goes stale; this is the routine way to start clean.
//!
//! **Who.** A person at the Admin floor (the owner token, an Owner or Admin
//! login) any time. A K2 shell tab is its workspace's agent (every process
//! in the tab carries its passport) and never the main session, so it is
//! refused ([`MAIN_ONLY`]) and can't ask either. An agent only for its own
//! workspace's main session: with "Can refresh its own pinned chat" on it
//! just runs; off, it gets [`NEEDS_PERSON`], which the walls teach as the
//! `chat.refresh` card (`permission::actions::chat_refresh`). A sidecar has
//! its own chat, so it is refused ([`MAIN_ONLY`]), and so is a sandboxed
//! session. Another workspace's chat: [`OTHER_WORKSPACE`], unless the asker
//! manages it ([`manages`]: it hired it, or "Let this agent manage agents" is
//! on) and its permission cards are on; then [`NEEDS_PERSON_OTHER`], which
//! the walls teach as the `chat.refresh-other` card
//! (`permission::actions::chat_refresh_other`, prd-permission-card-tiers-v1
//! §6.2). Main session or sidecar, never a sandboxed one.
//!
//! **What a refresh keeps** (`pinned_chat::run_swap`, which treats any swap
//! onto the same harness as a refresh):
//! - `workspace_sessions.session_id` moves to the new chat. The old chat's
//!   transcript stays where the CLI wrote it, in Chat history.
//! - The Thread moves with it (`hold_thread_for_new_chat`): the id it's keyed
//!   on is the provider's chat id, so a new chat would otherwise open empty.
//!   A premint harness moves it at the pin; a self-minting one (codex, pi, …)
//!   when K2 finds the new id, up to about a minute later, and until then
//!   the workspace address shows the old key. A daemon restart in that window
//!   strands the history on the old key (kept, not shown). For two minutes the
//!   resolver won't converge on the newest chat on disk, which is the old one
//!   until the new chat writes something.
//! - The next chat gets a summary of the old one, the agent's note and the
//!   handoff file, once its CLI is ready (`send_message_after_spawn`).
//!
//! **What it stops.** The pinned chat's process, at once: there is no wait for
//! idle, so a running turn stops where it is (what it already wrote is in the
//! old transcript, and the summary is taken before the kill). The k2-ptyd
//! session ends with it (`kill` then `AckExit`). Sidecars keep running.
//! Heartbeats on the pinned chat follow it; ones with their own session stay
//! on theirs and are listed in the answer.
//!
//! **Ids.** Three things are called a session id here and they differ: a
//! passport's is the daemon's PTY id, `K2_SESSION_ID` is the provider's chat
//! id when the argv names one (else the PTY id, fixed at spawn), and
//! `workspace_sessions.session_id` is the provider's chat id (NULL until a
//! self-minting CLI's is found). So "is this the main session" compares the
//! passport's map key, never `K2_SESSION_ID`, and "which chat is being
//! replaced" reads the row, never the caller's environment.

use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::sidecar_routes::{AgentCaller, Caller};
use k2_core::workspace::canonical_swap::{normalize_harness, store_refresh_note, NOTES_CHAR_CAP};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::{cli_name, product_name};

pub const ROUTE: &str = "/cli/agent/refresh";
pub const MAX_BODY: usize = crate::agent_harness::MAX_BODY;
/// The card action its walls teach.
pub const CARD_ACTION: &str = "chat.refresh";
/// An agent asking with the switch off.
pub const NEEDS_PERSON: &str = "chat_refresh_needs_person";
/// A sidecar, or a sandboxed session.
pub const MAIN_ONLY: &str = "chat_refresh_main_only";

/// A K2 shell tab's refusal: what to do instead.
pub(crate) const SHELL_TAB_REFUSED: &str = concat!(
    "a ",
    product_name!(),
    " shell tab counts as its workspace's agent (anything started in it carries the tab's passport), and only the workspace's main session \
     refreshes its chat: ask your person, or a person refreshes it from their own login (the Chat's menu in ",
    product_name!(),
    ", or ",
    cli_name!(),
    " agent refresh from a terminal outside ",
    product_name!(),
    ")"
);
/// The last refresh's new chat has no id yet.
pub const SETTLING: &str = "chat_refresh_settling";
/// Another workspace's chat, for an agent that can't ask for it.
pub const OTHER_WORKSPACE: &str = "other_workspace";
/// Another workspace's chat, for an agent that manages it (admin cards on):
/// a person allows it on the `chat.refresh-other` card.
pub const NEEDS_PERSON_OTHER: &str = "chat_refresh_other_needs_person";
/// The card action that refusal's walls teach.
pub const OTHER_CARD_ACTION: &str = "chat.refresh-other";

/// Why an agent may ask to refresh another workspace's chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Manages {
    /// Its agent hired that workspace (the hire record; a shell tab's hire,
    /// or one made before hires were recorded, doesn't count).
    Hired,
    /// "Let this agent manage agents" is on for it.
    MayManageAgents,
}

/// Does the agent of `asker` manage `target`? Never its own.
pub(crate) fn manages(asker: &str, target: &str) -> Option<Manages> {
    if asker.is_empty() || asker == target {
        return None;
    }
    // K5 Admin Agent (C-5.3): no hirer right reaches an admin agent.
    if crate::admin_agent::ordinary::withholds(asker, target) {
        return None;
    }
    let hired = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::hire::ledger::hired_by_agent(&conn, asker, target)
    };
    if hired {
        return Some(Manages::Hired);
    }
    k2_core::workspace::settings::agents_can_manage_agents(asker).then_some(Manages::MayManageAgents)
}

/// May this passport ask a person to refresh `target` (another workspace)?
/// Not sandboxed, it manages `target`, and its admin cards are on.
fn may_ask_for_other(agent: &AgentCaller, target: &str) -> bool {
    // A card tier action: with the tiers off, `other_workspace` as before.
    k2_core::permission::gate::tiers_on()
        && !agent.sandboxed
        && k2_core::permission::gate::enabled_for(&agent.project_id)
        && manages(&agent.project_id, target).is_some()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Req {
    #[serde(default)]
    workspace: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    dry_run: bool,
}

fn refused(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "error": { "code": code, "hint": hint.into() }, "refreshed": false, "swapped": false }).to_string(),
    }
}

fn audit(caller: &Caller, outcome: &str, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        "chat-refresh",
        &caller.audit_user(),
        outcome.to_string(),
        ingress,
        "-",
        "cli",
    ));
}

/// The name a refresh's handoff is stamped from when an agent runs it.
pub(crate) fn agent_name(project_id: &str) -> String {
    k2_core::workspace_session_handles::workspace_address_name_shared(project_id).unwrap_or_else(|_| project_id.to_string())
}

/// May this agent passport refresh this (its own) workspace's chat now? The
/// one rule for both doors (`k2 agent refresh` and `k2 workspace
/// swap-canonical` on the same harness). `Err` is the refusal to send.
pub(crate) fn agent_gate(agent: &AgentCaller, project_id: &str, project_path: &str, notes: &str, mode: &str) -> Result<(), CliResponse> {
    if agent_may_refresh(agent, project_id)? {
        return Ok(());
    }
    if agent.project_id != project_id {
        return Err(needs_person_other(project_id, project_path, notes, mode));
    }
    Err(needs_person(project_id, project_path, notes, mode))
}

/// The main-session rule, for the route and for the `chat.refresh` card's
/// asker (`permission::actions::chat_refresh::gate_ask`): the passport's
/// map key is the workspace's own (not a sidecar's `tab-…`, not a
/// heartbeat's `<id>:hb:…`), and the session isn't sandboxed. The map key,
/// never `K2_SESSION_ID` (see the module doc).
pub(crate) fn is_main_session(agent: &AgentCaller, project_id: &str) -> bool {
    agent.map_key.as_deref() == Some(project_id) && !agent.sandboxed
}

/// `Ok(true)` it may run, `Ok(false)` a person has to allow it, `Err` it can't
/// ask at all. Another workspace's chat is never `Ok(true)`: a manager with
/// its admin cards on gets `Ok(false)` (the `chat.refresh-other` card); every
/// other agent, and a manager whose admin cards are off, `other_workspace`
/// with nothing to ask with.
fn agent_may_refresh(agent: &AgentCaller, project_id: &str) -> Result<bool, CliResponse> {
    if agent.project_id != project_id {
        if may_ask_for_other(agent, project_id) {
            return Ok(false);
        }
        return Err(refused(
            "403 Forbidden",
            OTHER_WORKSPACE,
            concat!(
                "an agent can't refresh another workspace's pinned chat; a person runs `",
                cli_name!(),
                " agent refresh <workspace>` from a terminal outside ",
                product_name!(),
                ". An agent that hired that workspace's agent, or that may manage agents, asks a person on a card when its permission cards are on (an agent hired before ",
                product_name!(),
                " recorded who hired whom counts only through \"Let this agent manage agents\")."
            ),
        ));
    }
    if !is_main_session(agent, project_id) {
        return Err(refused(
            "403 Forbidden",
            MAIN_ONLY,
            concat!("a sidecar can't refresh itself. A new sidecar knows nothing of this chat, so write a handover to a file first, then ask your main session (`", cli_name!(), " msg <workspace>`) to stop you and open a sidecar under a new name with `--brief <file>`. `", cli_name!(), " sidecar new` on the same name resumes this chat."),
        ));
    }
    Ok(k2_core::workspace::settings::agents_can_refresh_chat(project_id))
}

/// Is this session a microVM sandbox? The card paths ask it of the asking
/// session, as the route asks it of the passport's (a sandboxed session
/// is refused both ways). A session no longer in the map can't be a
/// live sandbox (as `vault_run_routes` reads it).
pub(crate) fn session_sandboxed(session_id: &str) -> bool {
    #[cfg(test)]
    if SANDBOXED_FOR_TESTS.with(|s| s.borrow().iter().any(|x| x == session_id)) {
        return true;
    }
    k2_core::session::SessionId::parse(session_id)
        .and_then(|id| crate::v2_session_map::lookup_by_session_id(&id))
        .is_some_and(|s| matches!(s.sandbox, k2_core::terminal::SandboxSpec::Microvm))
}

#[cfg(test)]
thread_local! {
    /// Tests: session ids that read as sandboxed on this thread.
    pub(crate) static SANDBOXED_FOR_TESTS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The refusal an agent gets with the switch off. With cards on for it, its
/// note is kept and named by hash, so the printed `Ask with:` line carries it
/// (the walls read `/error/notes` and `/error/mode`).
fn needs_person(project_id: &str, project_path: &str, notes: &str, mode: &str) -> CliResponse {
    let ws = agent_name(project_id);
    let hint = format!(
        "Refreshing ends this chat and starts a new one, so a person allows it. Finish your work first: when they run it, this chat ends \
         at once. Your note was not kept: save it to a file and give your person the whole command, with the file's full path, \
         `{CLI_NAME} agent refresh {ws} --notes-file <path>`, to run from a terminal outside {PRODUCT_NAME}. Or ask them to pick \"Continue in a new chat…\" in \
         the pinned chat's menu (tell them where the note is), or to turn on \"Let this agent refresh its pinned chat\" (Settings → Workspaces / Agents \
         → {ws} → Permissions)."
    );
    let mut error = json!({ "code": NEEDS_PERSON, "hint": hint, "workspace": ws });
    if k2_core::permission::gate::enabled_for(project_id) {
        error["hint"] = json!(format!(
            "Refreshing ends this chat and starts a new one, so a person allows it. Save your work first, then ask with the line below: \
             {PRODUCT_NAME} keeps your note for the card. Once you've asked, this chat can end at any moment, so start nothing long. Don't run \
             `{CLI_NAME} agent refresh` again: the card does it. Allowed, this chat ends and the new chat is told; denied, a `[permission:]` line \
             comes here. {ws}'s owner or an admin may also allow it from now on when they answer."
        ));
        if !notes.trim().is_empty() {
            match store_refresh_note(project_path, notes.trim()) {
                Ok(sha) => error["notes"] = json!(sha),
                Err(e) => return refused("500 Internal Server Error", "notes_not_saved", format!("could not keep your note for the card: {e}")),
            }
        }
        if mode == "full" {
            error["mode"] = json!("full");
        }
    }
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({ "error": error, "refreshed": false, "swapped": false }).to_string(),
    }
}

/// The refusal a managing agent (admin cards on) gets for another
/// workspace's chat: its note is kept in **that** workspace's folder (the
/// one the new chat reads) and named by hash, so the printed `Ask with:` line
/// carries it (`/error/workspace`, `/error/notes`, `/error/mode`).
fn needs_person_other(target_id: &str, target_path: &str, notes: &str, mode: &str) -> CliResponse {
    let target = agent_name(target_id);
    let hint = format!(
        "Refreshing {target}'s pinned chat ends its current chat at once (anything it's doing stops) and starts a new one, so a person \
         allows it. Ask with the line below: {PRODUCT_NAME} keeps your note for {target}'s new chat, and the person sees it on the card. \
         Don't run `{CLI_NAME} agent refresh {target}` again: the card does it. Allowed, {target}'s new chat gets a summary of the old one \
         and your note; either way a `[permission:]` line comes to you. The card is once: there is no standing switch for \
         refreshing another agent."
    );
    let mut error = json!({ "code": NEEDS_PERSON_OTHER, "hint": hint, "workspace": target });
    if !notes.trim().is_empty() {
        match store_refresh_note(target_path, notes.trim()) {
            Ok(sha) => error["notes"] = json!(sha),
            Err(e) => return refused("500 Internal Server Error", "notes_not_saved", format!("could not keep your note for the card: {e}")),
        }
    }
    if mode == "full" {
        error["mode"] = json!("full");
    }
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({ "error": error, "refreshed": false, "swapped": false }).to_string(),
    }
}

/// Handler for `POST /cli/agent/refresh`. Body: `{workspace?, notes?, mode?,
/// dryRun?}`; an agent may leave `workspace` out (its own).
pub fn handle(body: &[u8], caller: &Caller, ingress: &str) -> CliResponse {
    match caller {
        Caller::WrongCredential => {
            return refused(
                "403 Forbidden",
                "wrong_credential",
                concat!(cli_name!(), " agent refresh takes the owner token, a Connect login, or a ", product_name!(), " session passport (not an app pass, API key, or API cell)"),
            )
        }
        Caller::Invalid => return refused("403 Forbidden", "invalid_token", "invalid or missing token"),
        Caller::Shell { .. } => {
            audit(caller, "refused:shell_tab", ingress);
            return refused("403 Forbidden", MAIN_ONLY, SHELL_TAB_REFUSED);
        }
        _ => {}
    }
    let req: Req = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return refused("400 Bad Request", "usage", format!("parse agent refresh request: {}", e.to_string().replace('"', "'"))),
    };
    let mode = match req.mode.trim() {
        "" | "recent" => "recent",
        "full" => "full",
        other => return refused("400 Bad Request", "usage", format!("mode must be recent or full (got {other})")),
    };
    if req.notes.chars().count() > NOTES_CHAR_CAP {
        return refused("400 Bad Request", "notes_too_long", format!("notes are at most {NOTES_CHAR_CAP} characters"));
    }
    let token = match (req.workspace.trim(), caller) {
        ("", Caller::Agent(agent)) => agent.project_id.clone(),
        ("", _) => return refused("400 Bad Request", "usage", concat!("usage: ", cli_name!(), " agent refresh <workspace> [--note <text> | --notes-file <path>] [--full] [--dry-run]")),
        (w, _) => w.to_string(),
    };
    let target = match crate::agent_harness::resolve(&token) {
        Ok(t) => t,
        Err(r) => return r,
    };
    let mut needs_a_person = false;
    let from = match caller {
        Caller::Agent(agent) => {
            // A dry run keeps no note and hands out no line to ask with: run
            // on that line, a card would carry no note.
            match agent_may_refresh(agent, &target.id) {
                Err(r) => {
                    audit(caller, "refused", ingress);
                    return r;
                }
                Ok(false) if req.dry_run => needs_a_person = true,
                Ok(false) if agent.project_id != target.id => {
                    audit(caller, "refused:other_needs_person", ingress);
                    return needs_person_other(&target.id, &target.path, &req.notes, mode);
                }
                Ok(false) => {
                    audit(caller, "refused", ingress);
                    return needs_person(&target.id, &target.path, &req.notes, mode);
                }
                Ok(true) => {}
            }
            agent_name(&target.id)
        }
        Caller::Login { username } => {
            use k2_core::connect_users::Role;
            match k2_core::connect_users::role_for_user(username) {
                Some(Role::Owner) | Some(Role::Admin) => username.clone(),
                other => {
                    audit(caller, "refused:admin_only", ingress);
                    let role = other.map(|r| r.as_wire()).unwrap_or("unknown");
                    return refused(
                        "403 Forbidden",
                        "admin_only",
                        format!("refreshing a pinned chat needs the owner or an Admin login; you are signed in as {role}"),
                    );
                }
            }
        }
        // A K5 Admin Agent's refresh (its policy step decided): the line
        // says it came from that agent, never from the owner.
        Caller::AdminAgent(a) => agent_name(a.workspace_id()),
        // 0.46.0 stamp rule: the owner's linked username, else `owner`.
        _ => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),
    };

    let current = crate::agent_harness::current_harness(&target.id, &target.path);
    let harness = match normalize_harness(&current) {
        Ok(h) => h,
        Err(_) => {
            return refused(
                "409 Conflict",
                "chat_refresh_custom",
                format!("{} runs on {current}, a custom program, so {PRODUCT_NAME} has no chat to summarize. Restart it with `{CLI_NAME} agent restart`.", target.handle),
            )
        }
    };
    let launches = match crate::pinned_chat::preflight_harness(&target.path, harness) {
        Ok(found) => found,
        Err(r) => {
            audit(caller, &format!("refused:{}:{harness}", crate::pinned_chat::HARNESS_NOT_INSTALLED), ingress);
            return r;
        }
    };
    let own_session = crate::agent_harness::own_session_heartbeats(&target.id);
    if req.dry_run {
        return CliResponse::ok_json(
            json!({
                "refreshed": false,
                "dryRun": true,
                "workspace": target.handle,
                "path": target.path,
                "harness": harness,
                "launches": launches,
                "noteChars": req.notes.trim().chars().count(),
                "needsPerson": needs_a_person,
                "ownSessionHeartbeats": own_session,
            })
            .to_string(),
        );
    }
    match crate::pinned_chat::run_swap(&target.path, harness, mode, &req.notes, &from, None) {
        Err(r) => {
            audit(caller, &format!("failed:{harness}"), ingress);
            r
        }
        Ok(mut v) => {
            audit(caller, &format!("refreshed:{harness}"), ingress);
            let from_session = v["fromSessionId"].as_str().unwrap_or("").to_string();
            let o = v.as_object_mut().expect("run_swap answers an object");
            o.insert("workspace".into(), Value::String(target.handle.clone()));
            o.insert("path".into(), Value::String(target.path.clone()));
            o.insert("harness".into(), Value::String(harness.to_string()));
            o.insert("oldChatInHistory".into(), json!(crate::agent_harness::listed_in_history(&target.path, &from_session)));
            o.insert("ownSessionHeartbeats".into(), json!(own_session));
            CliResponse::ok_json(v.to_string())
        }
    }
}

#[cfg(test)]
#[path = "chat_refresh_tests.rs"]
mod tests;
