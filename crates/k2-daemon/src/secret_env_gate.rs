//! Who may hand an agent a vault secret by naming it in an environment.
//!
//! Naming a `k2v://` vault secret in a preset or start environment requires an
//! Owner, or a grant for the workspace that receives it (given by an Owner with
//! `vault grant`).
//!
//! - **A preset** starts agents in any workspace, so only a grant for every
//!   workspace (`ws:*`) covers it. Without one, an Admin doesn't save one that names a secret it
//!   didn't name, nor change the command or environment of one that names
//!   any. Its name, icon, order and on/off switch stay an Admin's.
//! - **A start**: each secret the request names is one the workspace has a
//!   grant for, or the start is a saved preset's own: its program, its
//!   arguments and its environment, all of each. The apps start a preset by
//!   its command and name no secret; a sidecar takes its preset's
//!   environment from the saved row.
//!
//! A preset is looked at only when someone saves it. What is already
//! saved keeps working.

use std::collections::{BTreeMap, HashMap};

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::db::schema::AgentPreset;
use k2_core::workspace::agent_resolve::{parse_command_string, preset_env};

use crate::cli_response::CliResponse;
use crate::permission::request_refs::{may_use, preset_refs, ANY_WORKSPACE};

/// The refusal's code (the vault's own for a step an Owner confirms).
pub const CODE: &str = "vault_owner_confirm_required";

/// `owner` (the owner token) or `login:<name>` of an Owner login.
pub fn is_owner(opener: Option<&str>) -> bool {
    match opener {
        Some("owner") => true,
        Some(o) => o.strip_prefix("login:").and_then(k2_core::connect_users::role_for_user).is_some_and(|r| r == k2_core::connect_users::Role::Owner),
        None => false,
    }
}

fn refused(hint: String) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: serde_json::json!({ "error": { "code": CODE, "hint": hint } }).to_string(),
    }
}

/// The same environment, however its JSON is written.
fn same_env(a: Option<&str>, b: Option<&str>) -> bool {
    let read = |e: Option<&str>| e.filter(|s| !s.trim().is_empty()).map(|s| preset_env(s).map_err(|_| s.to_string()));
    read(a) == read(b)
}

/// The secret an Admin's save of a preset would hand out, if any: `old` is
/// the saved row's command and environment, `new` what it would become.
fn handed_out(old: Option<(&str, Option<&str>)>, new: (&str, Option<&str>)) -> Option<String> {
    let before = old.map(|(c, e)| preset_refs(c, e)).unwrap_or_default();
    let mut after = preset_refs(new.0, new.1);
    after.retain(|r| !may_use(ANY_WORKSPACE, r));
    if let Some(added) = after.iter().find(|r| !before.contains(r)) {
        return Some(added.clone());
    }
    let changed = old.is_some_and(|(c, e)| c != new.0 || !same_env(e, new.1));
    after.into_iter().next().filter(|_| changed)
}

/// What a preset write asks to save, as its own route parsed it. `None`:
/// not in the request.
#[derive(Debug, Clone, Default)]
pub struct PresetWrite {
    /// The preset it updates.
    pub id: Option<String>,
    pub command: Option<String>,
    pub env: Option<String>,
}

/// Before a preset is created or updated by `opener`.
pub fn preset_save(opener: Option<&str>, asked: &PresetWrite) -> Option<CliResponse> {
    if is_owner(opener) {
        return None;
    }
    let old = asked.id.as_deref().and_then(|id| {
        let db = k2_core::db::shared();
        let conn = db.lock();
        AgentPreset::get(&conn, id).ok()
    });
    let command = asked.command.clone().or_else(|| old.as_ref().map(|o| o.command.clone())).unwrap_or_default();
    let env = asked.env.clone().or_else(|| old.as_ref().and_then(|o| o.env.clone()));
    let secret = handed_out(old.as_ref().map(|o| (o.command.as_str(), o.env.as_deref())), (&command, env.as_deref()))?;
    Some(refused(format!(
        "This preset hands {secret} from the vault to every agent that starts with it, so an Owner saves it: nothing was changed. Ask an Owner to make this change. An Admin changes the name, icon, order and on/off switch."
    )))
}

/// Before a session starts `command` `args` with the environment `opener`'s
/// client sent.
pub fn start(opener: Option<&str>, workspace_id: &str, command: Option<&str>, args: &[String], env: &HashMap<String, String>) -> Option<CliResponse> {
    let mut named: Vec<&String> = env.values().filter(|v| k2_vault::refs::VaultRef::is_ref(v)).collect();
    if named.is_empty() || is_owner(opener) {
        return None;
    }
    named.sort();
    let asked: BTreeMap<String, String> = env.clone().into_iter().collect();
    let a_saved_preset = || {
        let presets = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            AgentPreset::list(&conn).unwrap_or_default()
        };
        presets.iter().any(|p| {
            let (program, its_args) = parse_command_string(&p.command);
            command == Some(program.as_str()) && args == its_args && p.env.as_deref().and_then(|e| preset_env(e).ok()).as_ref() == Some(&asked)
        })
    };
    let r = named.into_iter().find(|v| !may_use(workspace_id, v)).filter(|_| !a_saved_preset())?.trim();
    let handle = if workspace_id.is_empty() { "this folder's workspace".to_string() } else { crate::caller_who::ws_handle(workspace_id) };
    let name = r.rsplit('/').next().unwrap_or(r);
    Some(refused(format!(
        "This start names {r} from the {PRODUCT_NAME} vault, and {handle} has no grant for it: nothing was started. Ask an Owner to run {CLI_NAME} vault grant {name} --to ws:{handle} --as env, start a saved preset as it is, or leave it out."
    )))
}

#[cfg(test)]
#[path = "secret_env_gate_tests.rs"]
mod tests;
