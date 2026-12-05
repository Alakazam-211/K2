//! Hires and setup steps, and the switches they turn on.
//!
//! 0.46.20 made a person's hire (a template hire, `/cli/agents/hire`, a
//! `/v1/w` hire, the first-run Kessel setup) leave every switch off and
//! answer how to turn each on. 0.47.0 goes back to 0.46.19 (Rosson 12-05):
//! the hire turns on what the person picked, each switch behind its own
//! role floor, so a step leaves nothing off and [`with_switches_off`]
//! answers an empty list (no `notice`, `turnOn` or `turnOnRequest`). The
//! helpers stay for an answer that still has something to say.
//!
//! The hire doors stay in `presence::DOORS`; their test runs each one.
//!
//! An agent hiring an agent passes on only what it holds
//! (`hire_permissions`, `first_run_grants`): that path doesn't come here.

use std::cell::RefCell;

use serde_json::{json, Value};

use super::presence::{Credential, Loosening};
use crate::cli_response::CliResponse;

/// The routes in `presence::DOORS` that are a person's hire or setup step:
/// each one makes the agent with the switch off.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn is_door(path: &str) -> bool {
    matches!(path, crate::hire_routes::CLI_HIRE | "/v1/w" | "/cli/first-run/kessel")
}

/// A switch the step left off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Left {
    /// The `/cli/agent-access/set` toggle (`app_core:<core>` for an App core).
    pub toggle: String,
    pub label: String,
    /// The new agent's handle.
    pub handle: String,
    /// The gate's code: `vault_confirm_required`, or `desktop_only` for the
    /// desktop-only set.
    pub code: String,
}

impl Left {
    fn desktop_only(&self) -> bool {
        self.code == super::DESKTOP_ONLY
    }
}

thread_local! {
    static STEP: RefCell<Option<Vec<Left>>> = const { RefCell::new(None) };
}

/// Run a person's hire or setup step. Returns what it left off: nothing
/// since 0.47.0 (the gate passes a person by role).
pub(crate) fn with_switches_off<T>(f: impl FnOnce() -> T) -> (T, Vec<Left>) {
    let before = STEP.with(|s| s.replace(Some(Vec::new())));
    let out = f();
    let step = STEP.with(|s| s.replace(before));
    (out, step.unwrap_or_default())
}

/// The agents a step left switches off on, in the order it met them (a
/// recipe makes several).
fn handles(left: &[Left]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for l in left {
        if !out.contains(&l.handle.as_str()) {
            out.push(l.handle.as_str());
        }
    }
    out
}

/// The words that say which switches stayed off and how to turn them on,
/// one agent at a time. `held`: what a recipe held off for every member.
pub(crate) fn notice_text(left: &[Left], held: &[String]) -> Option<String> {
    let agents = handles(left);
    let single = agents.len() <= 1;
    let mut parts: Vec<String> = Vec::new();
    if !held.is_empty() && !single {
        parts.push(format!("Held off for every member: {}.", held.join(", ")));
    }
    let groups: Vec<&str> = if agents.is_empty() { vec!["the agent"] } else { agents };
    for handle in groups {
        let mine = |l: &&Left| l.handle == handle;
        let mut together: Vec<String> = if single { held.to_vec() } else { Vec::new() };
        together.extend(left.iter().filter(mine).filter(|l| !l.desktop_only()).map(|l| l.label.clone()));
        together.dedup();
        let alone: Vec<&str> = left.iter().filter(mine).filter(|l| l.desktop_only()).map(|l| l.label.as_str()).collect();
        let who = if single { String::new() } else { format!("For {handle}: ") };
        if !together.is_empty() {
            parts.push(format!(
                "{who}These switches are off: {}. Turn them on in Settings → Agents → {handle} → Permissions; one confirm (Touch ID or your password) turns them all on.",
                together.join(", ")
            ));
        }
        if !alone.is_empty() {
            parts.push(format!("{who}Turn each of these on by itself at the desktop: {}.", alone.join(", ")));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// Add what stayed off to a hire's answer: `notice`, `turnOn` (each switch
/// with its agent) and the requests that turn them on, one per agent and
/// never merged (`turnOnRequests`; `turnOnRequest` when there is one agent).
/// The desktop-only set is in neither request.
pub(crate) fn add_notice(v: &mut Value, left: &[Left]) {
    if left.is_empty() || !v.is_object() {
        return;
    }
    if let Some(n) = notice_text(left, &[]) {
        v["notice"] = json!(n);
    }
    v["turnOn"] = left
        .iter()
        .map(|l| {
            let (toggle, core) = l.toggle.split_once(':').map_or((l.toggle.as_str(), None), |(t, c)| (t, Some(c)));
            json!({ "workspace": l.handle, "toggle": toggle, "core": core, "setting": l.label, "desktopOnly": l.desktop_only() })
        })
        .collect();
    let requests: Vec<Value> = handles(left)
        .into_iter()
        .filter_map(|handle| {
            let batch: Vec<&str> = left.iter().filter(|l| l.handle == handle && !l.desktop_only()).map(|l| l.toggle.as_str()).collect();
            (!batch.is_empty()).then(|| json!({ "route": super::SET, "body": { "workspace": handle, "toggles": batch, "value": true } }))
        })
        .collect();
    if requests.len() == 1 {
        v["turnOnRequest"] = requests[0].clone();
    }
    if !requests.is_empty() {
        v["turnOnRequests"] = json!(requests);
    }
}

/// [`add_notice`] on a JSON answer.
pub(crate) fn with_notice(mut r: CliResponse, left: &[Left]) -> CliResponse {
    if left.is_empty() || !r.status.starts_with('2') {
        return r;
    }
    match serde_json::from_str::<Value>(&r.body) {
        Ok(mut v) if v.is_object() => {
            add_notice(&mut v, left);
            r.body = v.to_string();
        }
        // A text answer (`?format=text`): the notice as its last line.
        _ => {
            if let Some(n) = notice_text(left, &[]) {
                r.body = format!("{}\n{n}\n", r.body.trim_end());
            }
        }
    }
    r
}

/// The hire's caller as the gate reads it: a login on a paired phone
/// (`presence::with_answer_phone`) is the phone.
pub(crate) fn credential_of(who: &crate::compute_routes::Who) -> Credential {
    use crate::compute_routes::Who;
    match who {
        Who::Owner => Credential::OwnerToken,
        Who::Login { username, .. } => match super::presence::answer_phone() {
            Some(p) => Credential::Phone(p),
            None => Credential::Login { username: username.clone() },
        },
        _ => Credential::Other,
    }
}

/// A hire's `dbAccess` above off, taken off the request: it is never set
/// at the hire ([`db_access_after`] records it as left off).
pub(crate) fn take_db_access(v: &mut Option<String>) -> Option<String> {
    let val = v.as_deref().map(str::trim).filter(|s| !s.is_empty() && *s != "off").map(str::to_string)?;
    *v = None;
    Some(val)
}

fn db_rank(v: &str) -> u8 {
    match v {
        "write" => 2,
        "read" => 1,
        _ => 0,
    }
}

/// The hire's `dbAccess` (`read`/`write`) on the agent at `path`: a raise
/// goes through the gate, which in a hire step leaves it off and records
/// it; outside one it is written only when the gate passes.
pub(crate) fn db_access_after(cred: &Credential, workspace_id: &str, path: &str, value: &str) {
    if db_rank(value) <= db_rank(&k2_core::workspace::settings::db_agent_access_for_path(path)) {
        return;
    }
    let act = Loosening::new(workspace_id, "db_agent_create", None);
    if super::presence::require_for_loosening(cred, &act, super::presence::Proof::None).is_ok() {
        if let Err(e) = k2_core::workspace::settings::update_project_setting(path, "db_agent_access", value) {
            k2_core::log_debug!("[hire] database access for {path}: {e}");
        }
    }
}
