//! Hires and setup steps that turn a new agent's switches on (0.46.20).
//!
//! A template hire (`/cli/agents/hire`), a `/v1/w` hire and the first-run
//! Kessel setup turn on the switches the person picked. Each one is a
//! loosening, so each takes the same fresh confirm Settings asks for: the
//! request carries `confirmTokens: {"<toggle>": "<token>"}`, each minted for
//! `agent-access-on` bound to `hire:<new agent's handle>:<toggle>`
//! ([`bound`]). A template hire's dry run lists them (`confirms`).
//!
//! A switch without its confirm stays off, and the hire still goes ahead:
//! its answer lists what stayed off (`needsConfirm`, each with the confirm
//! it takes) and says `Turn these on in Settings: …` (`notice`). A paired
//! phone's login, the desktop-only set and any credential that is not a
//! person never turn one on here.
//!
//! An agent hiring an agent passes on only what it holds
//! (`hire_permissions`, `first_run_grants`): that path doesn't come here.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::{json, Value};

use super::presence::{Credential, Loosening, CONFIRM_ACTION};
use crate::cli_response::CliResponse;

/// The routes in `presence::DOORS` that are a person's hire or setup step:
/// without its confirms each one makes the agent with the switch off.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn is_door(path: &str) -> bool {
    matches!(path, crate::hire_routes::CLI_HIRE | "/v1/w" | "/cli/first-run/kessel")
}

/// The binding's first part: a hire's confirm is never one for a live
/// agent's `<workspace id>:<toggle>`.
pub const PREFIX: &str = "hire";

/// What a hire's confirm for `toggle` binds to.
pub(crate) fn bound(handle: &str, toggle: &str) -> String {
    format!("{PREFIX}:{handle}:{toggle}")
}

/// The request's confirms (`confirmTokens`). Absent: none.
pub(crate) fn tokens_of(body: &Value) -> Result<BTreeMap<String, String>, CliResponse> {
    let usage = || super::refuse(400, "usage", "confirmTokens is an object of \"<toggle>\": \"<confirm token>\"");
    match body.get("confirmTokens") {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| v.as_str().map(|t| (k.trim().to_string(), t.trim().to_string())).ok_or_else(usage))
            .collect(),
        Some(_) => Err(usage()),
    }
}

/// A switch the step left off, and the confirm it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Left {
    pub toggle: String,
    pub label: String,
    pub bound: String,
    /// The gate's refusal code.
    pub code: String,
}

struct Step {
    tokens: BTreeMap<String, String>,
    left: Vec<Left>,
}

thread_local! {
    static STEP: RefCell<Option<Step>> = const { RefCell::new(None) };
}

/// Run a person's hire or setup step with the request's confirms: each
/// switch it turns on takes its own ([`in_step`]). Returns what stayed off.
pub(crate) fn with_confirms<T>(tokens: BTreeMap<String, String>, f: impl FnOnce() -> T) -> (T, Vec<Left>) {
    let before = STEP.with(|s| s.replace(Some(Step { tokens, left: Vec::new() })));
    let out = f();
    let step = STEP.with(|s| s.replace(before));
    (out, step.map(|s| s.left).unwrap_or_default())
}

/// The gate inside a hire step (`presence::gate` asks first): `None` off a
/// hire step. A person's own login or the owner token turns the switch on
/// with its confirm; anything else leaves it off and is recorded.
pub(super) fn in_step(cred: &Credential, act: &Loosening) -> Option<Result<String, CliResponse>> {
    let active = STEP.with(|s| s.borrow().is_some());
    if !active {
        return None;
    }
    let handle = crate::sidecar_routes::workspace_by_id(&act.workspace_id).map(|w| w.handle).unwrap_or_else(|| act.workspace_id.clone());
    let key = match &act.core {
        Some(c) => format!("{}:{c}", act.toggle),
        None => act.toggle.clone(),
    };
    let b = bound(&handle, &key);
    let label = super::presence::label_of(&act.toggle, act.core.as_deref());
    let out = match cred {
        Credential::Phone(_) => Err(super::refuse(403, super::PHONE_ON, super::PHONE_ON_HINT)),
        Credential::Other => Err(super::refuse(403, super::presence::NOT_A_PERSON, "only a person turns an agent's permissions on")),
        _ if super::desktop_only(&act.toggle, act.on()) => Err(super::refuse(403, super::DESKTOP_ONLY, super::desktop_only_hint(&act.toggle))),
        Credential::OwnerToken | Credential::Login { .. } => {
            let token = STEP.with(|s| s.borrow_mut().as_mut().and_then(|st| st.tokens.remove(&key)));
            match (token, cred.stamp()) {
                (Some(t), Some(stamp)) => super::presence::take_confirm(&stamp, CONFIRM_ACTION, &b, &t).map(|_| "hire-confirm".to_string()),
                _ => Err(confirm_required(&label, &b)),
            }
        }
    };
    if let Err(r) = &out {
        let code = serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v["error"]["code"].as_str().map(str::to_string)).unwrap_or_default();
        let left = Left { toggle: key, label, bound: b, code };
        STEP.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.left.push(left);
            }
        });
    }
    Some(out)
}

fn confirm_required(label: &str, b: &str) -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": {
                "code": super::presence::CONFIRM_REQUIRED,
                "hint": format!("turning on \"{label}\" at a hire needs you present: send its confirm in confirmTokens (the confirm's action {CONFIRM_ACTION}, bound to {b}), or turn it on in Settings"),
                "action": CONFIRM_ACTION,
                "secretId": b,
            }
        })
        .to_string(),
    }
}

/// Add what stayed off to a hire's answer: `needsConfirm` (each with the
/// confirm it takes) and the `notice`.
pub(crate) fn add_notice(v: &mut Value, left: &[Left]) {
    if left.is_empty() || !v.is_object() {
        return;
    }
    let names: Vec<&str> = left.iter().map(|l| l.label.as_str()).collect();
    v["notice"] = json!(format!("Turn these on in Settings: {}.", names.join(", ")));
    v["needsConfirm"] = left
        .iter()
        .map(|l| json!({ "toggle": l.toggle, "setting": l.label, "code": l.code, "action": CONFIRM_ACTION, "secretId": l.bound }))
        .collect();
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
            let mut v = json!({});
            add_notice(&mut v, left);
            r.body = format!("{}\n{}\n", r.body.trim_end(), v["notice"].as_str().unwrap_or_default());
        }
    }
    r
}

/// The confirm sheet's words for a hire's binding (`hire:<handle>:<toggle>`):
/// the agent may not exist yet.
pub(crate) fn confirm_reason(b: &str) -> Option<Result<String, String>> {
    let rest = b.strip_prefix(PREFIX)?.strip_prefix(':')?;
    let mut parts = rest.splitn(3, ':');
    let (handle, toggle, core) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next());
    if handle.is_empty() || toggle.is_empty() {
        return Some(Err("that isn't a hire's switch".into()));
    }
    let label = super::presence::label_of(toggle, core);
    if label == toggle {
        return Some(Err(format!("{toggle:?} is not a switch this server confirms")));
    }
    Some(Ok(format!("turn on \"{label}\" for {handle}, the agent you're hiring")))
}

/// The confirms a person's hire takes, for its dry run: each switch the
/// rows say it would grant, by its gate name.
pub(crate) fn dry_run_confirms(handle: &str, granted: &[String]) -> Value {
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
        .filter(|(_, t)| !super::desktop_only(t, true))
        .map(|(a, t)| json!({ "permission": a, "toggle": t, "action": CONFIRM_ACTION, "secretId": bound(handle, t) }))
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
            let mut names: Vec<String> = held.to_vec();
            names.extend(left.iter().map(|l| l.label.clone()));
            names.dedup();
            v["notice"] = json!(format!("Turn these on in Settings: {}.", names.join(", ")));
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

/// A hire's `dbAccess` above off, taken off the request: it is set after
/// the agent is made ([`db_access_after`]), through the gate.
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

/// Set the hire's `dbAccess` (`read`/`write`) on the agent at `path`: a
/// raise takes its confirm (`hire:<handle>:db_agent_create`); without it
/// the access stays as it was and the step records it.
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
