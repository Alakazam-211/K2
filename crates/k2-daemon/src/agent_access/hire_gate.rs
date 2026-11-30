//! Hires and setup steps make a new agent with its switches OFF (0.46.20).
//!
//! A template hire (`/cli/agents/hire`), a `/v1/w` hire and the first-run
//! Kessel setup never turn one of the new agent's switches on, whoever asks
//! (the owner token, a person's login, a paired phone): each switch the
//! person picked is a loosening, and a hire request carries no presence. The
//! agent is made, every such switch stays off, and the answer says exactly
//! which ones to turn on and how (the Steward's ruling (1), 0.46.20):
//!
//! - `notice`: the switches by their Settings labels, and where to turn
//!   them on (Settings → Agents → <agent> → Permissions; one confirm turns
//!   them all on);
//! - `turnOn`: each one (`toggle`, `core`, `setting`, `desktopOnly`);
//! - `turnOnRequest`: the body of the one `POST /cli/agent-access/set` that
//!   turns them on together with one confirm (`toggles`, the batch confirm,
//!   `super::batch`). The desktop-only set is left out of it: each of those
//!   is turned on by itself at the desktop.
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

/// Run a person's hire or setup step: every switch it would turn on stays
/// off ([`in_step`]). Returns what stayed off.
pub(crate) fn with_switches_off<T>(f: impl FnOnce() -> T) -> (T, Vec<Left>) {
    let before = STEP.with(|s| s.replace(Some(Vec::new())));
    let out = f();
    let step = STEP.with(|s| s.replace(before));
    (out, step.unwrap_or_default())
}

/// The gate inside a hire step (`presence::gate` asks first): `None` off a
/// hire step. In one, the switch stays off, whoever asks, and is recorded.
pub(super) fn in_step(_cred: &Credential, act: &Loosening) -> Option<Result<String, CliResponse>> {
    let active = STEP.with(|s| s.borrow().is_some());
    if !active {
        return None;
    }
    let handle = crate::sidecar_routes::workspace_by_id(&act.workspace_id).map(|w| w.handle).unwrap_or_else(|| act.workspace_id.clone());
    let toggle = match &act.core {
        Some(c) => format!("{}:{c}", act.toggle),
        None => act.toggle.clone(),
    };
    let label = super::presence::label_of(&act.toggle, act.core.as_deref());
    let desktop = super::desktop_only(&act.toggle, act.on());
    let r = if desktop {
        super::refuse(403, super::DESKTOP_ONLY, super::desktop_only_hint(&act.toggle))
    } else {
        super::refuse(
            403,
            super::presence::CONFIRM_REQUIRED,
            format!("a hire makes \"{label}\" off: turn it on in Settings → Agents → {handle} → Permissions (it asks you to confirm)"),
        )
    };
    let code = if desktop { super::DESKTOP_ONLY } else { super::presence::CONFIRM_REQUIRED };
    STEP.with(|s| {
        if let Some(left) = s.borrow_mut().as_mut() {
            if !left.iter().any(|l| l.toggle == toggle && l.handle == handle) {
                left.push(Left { toggle, label, handle, code: code.to_string() });
            }
        }
    });
    Some(Err(r))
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

/// A person's dry run: each switch the rows say the hire would grant, by
/// its gate name; the real hire makes each of them off.
pub(crate) fn dry_run_off(granted: &[String]) -> Value {
    granted
        .iter()
        .filter_map(|a| {
            let t = if a == k2_core::hire::template::permissions::CARDS_ROW {
                Some("permission_cards")
            } else {
                crate::permission::actions::switches::gate_toggle_of(a)
            };
            t.map(|t| (a, t))
        })
        .map(|(a, t)| {
            json!({ "permission": a, "toggle": t, "setting": super::presence::label_of(t, None), "desktopOnly": super::desktop_only(t, true) })
        })
        .collect()
}

/// A person's recipe hire (`/cli/agent-instances/hire`, `/v1/agents/hire`
/// as the owner): the switches a member would get on at creation
/// (`dbAccess` above off, `chatManage`) come off the request; each member
/// is made with them off. Returns the settings held, for the notice.
pub(crate) fn strip_recipe_switches(raw: &mut Value) -> Vec<String> {
    let mut held = Vec::new();
    let mut strip = |m: &mut Value| {
        let Some(o) = m.as_object_mut() else { return };
        if o.get("dbAccess").and_then(Value::as_str).is_some_and(|d| matches!(d.trim(), "read" | "write")) {
            o.remove("dbAccess");
            held.push(super::presence::label_of("db_agent_create", None));
        }
        if o.get("chatManage") == Some(&Value::Bool(true)) {
            o.remove("chatManage");
            held.push(super::presence::label_of("chat_manage", None));
        }
    };
    if let Some(a) = raw.get_mut("agent") {
        strip(a);
    }
    if let Some(ms) = raw.get_mut("members").and_then(Value::as_array_mut) {
        ms.iter_mut().for_each(&mut strip);
    }
    held.sort();
    held.dedup();
    held
}

/// The recipe's answer with what [`strip_recipe_switches`] held off and
/// what its members' templates left off (`left`).
pub(crate) fn recipe_notice(mut r: CliResponse, held: &[String], left: &[Left]) -> CliResponse {
    if (held.is_empty() && left.is_empty()) || !r.status.starts_with('2') {
        return r;
    }
    if let Ok(mut v) = serde_json::from_str::<Value>(&r.body) {
        if v.is_object() {
            add_notice(&mut v, left);
            if let Some(n) = notice_text(left, held) {
                v["notice"] = json!(n);
            }
            if !held.is_empty() {
                v["heldOff"] = json!(held);
            }
            r.body = v.to_string();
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
