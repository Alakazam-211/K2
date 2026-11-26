//! The checks the ordinary verbs make for a K5 Admin Agent (C-5.2–C-5.4,
//! C-7.8). Each is a no-op unless the actor is an admin agent now
//! ([`k2_core::admin_agent::actor_is_admin`]): in this build no agent is
//! (the rules the switch needs aren't present), so nothing reads beyond
//! that and no answer changes.
//!
//! - Connections add and remove, project membership, the hirer checks
//!   (`chat.refresh-other`, a managed agent's compute node list) and the
//!   org-chart bulletin refuse a target that is an admin agent, itself
//!   included (403 `target_is_admin_agent`, C-5.3).
//! - Terminal read of another workspace is refused (403
//!   `admin_agent_no_terminal_read`, C-5.2).
//! - A Member's agent: connecting to it and reading its inbox are refused
//!   (403 `admin_agent_no_read`, C-7.8).
//! - "Manage the org chart" is person only for every agent while an admin
//!   agent exists (403 `org_manage_person_only`, C-5.4).

use k2_core::admin_agent::{self as core, codes};

use super::Refusal;
use crate::cli_response::CliResponse;

/// The id of a workspace token (name, path, id), if K2 has it.
fn id_of(token: &str) -> Option<String> {
    crate::comms::resolve_target_project(token).map(|(_, id)| id)
}

fn members_agent(ws: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    core::is_members_agent_with(&conn, ws)
}

fn no_read(what: &str) -> CliResponse {
    Refusal::new(
        403,
        codes::NO_READ,
        format!("that agent was hired by a Member: an admin agent manages it but never {what}; a person does it"),
    )
    .response()
}

/// `/cli/connections` add or remove by agent `actor` to `target` (C-5.3, C-7.8).
pub fn connection_refusal(actor: &str, target: &str, action: &str) -> Option<CliResponse> {
    if !matches!(action, "add" | "remove") || !core::actor_is_admin(actor) {
        return None;
    }
    let id = id_of(target)?;
    if core::touches_admin_agent(actor, &id) {
        return Some(super::target_is_admin_refusal());
    }
    (action == "add" && members_agent(&id)).then(|| no_read("connects to it"))
}

/// A project membership change (add, remove, point of contact) by agent
/// `actor` for workspace id `target` (C-5.3).
pub fn member_refusal(actor: &str, target: &str) -> Option<CliResponse> {
    core::touches_admin_agent(actor, target).then(super::target_is_admin_refusal)
}

/// A hirer-derived right of `actor` over `target` (it hired it, or it may
/// manage agents): none while `actor` is an admin agent and `target` is one
/// (C-5.3). `true`: the right is withheld.
pub fn withholds(actor: &str, target: &str) -> bool {
    core::touches_admin_agent(actor, target)
}

/// `/cli/terminal/read` by agent `actor` of a session in `workspaces`
/// (C-5.2): refused for an admin agent unless every one is its own.
pub fn terminal_read_refusal(actor: &str, workspaces: &[String]) -> Option<CliResponse> {
    if !core::actor_is_admin(actor) || workspaces.iter().all(|w| w.trim() == actor.trim()) {
        return None;
    }
    Some(
        Refusal::new(
            403,
            codes::NO_TERMINAL_READ,
            format!("a {} Admin Agent doesn't read other agents' terminals; message the agent instead", k2_core::brand::PRODUCT_NAME),
        )
        .response(),
    )
}

/// Reading (or clearing) another workspace's inbox, at path or token
/// `target`, by agent `actor` (C-7.8).
pub fn inbox_read_refusal(actor: &str, target: &str) -> Option<CliResponse> {
    if !core::actor_is_admin(actor) {
        return None;
    }
    let id = id_of(target)?;
    (id != actor.trim() && members_agent(&id)).then(|| no_read("reads its inbox, files or messages"))
}

/// A "Manage the org chart" verb by an agent while an admin agent exists
/// (C-5.4).
pub fn org_manage_refusal() -> Option<CliResponse> {
    core::any_admin_agent().then(|| {
        Refusal::new(
            403,
            codes::ORG_MANAGE_PERSON_ONLY,
            format!("while this server has a {} Admin Agent, the Org Chart is changed by people only (Settings → Org Chart)", k2_core::brand::PRODUCT_NAME),
        )
        .response()
    })
}

/// The org bulletin written by agent `actor` for org `org_id`: refused when
/// an admin agent writes to an org with another admin agent in it (C-5.3).
pub fn bulletin_refusal(actor: &str, org_id: &str) -> Option<CliResponse> {
    if !core::actor_is_admin(actor) {
        return None;
    }
    let members = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::org_chart::store::members(&conn, org_id)
    };
    match members {
        Ok(m) if !m.iter().any(|w| w.trim() != actor.trim() && core::touches_admin_agent(actor, w)) => None,
        // An unreadable member list: refused (fail closed).
        _ => Some(super::target_is_admin_refusal()),
    }
}
