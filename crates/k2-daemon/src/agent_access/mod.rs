//! The Agent tab's switches from every door, and ON from a paired phone
//! (0.46.20, `.k2/prds/note-phone-signed-loosening-v2.md`).
//!
//! **agent-access-write-v1.** `POST /cli/agent-access/set` takes all twelve
//! Agent-tab switches: besides its own toggles, `remote_instruct`,
//! `dns_manage`, `mail_manage`, `db_agent_create` (db_agent_access write /
//! off) and `create_connections` run their old routes' entries, so their
//! rules are those routes' rules (the old routes stay). A paired-phone
//! login asking for ON gets 403 `phone_on_needs_signed_approval`; OFF from
//! a phone follows the normal role and owner rules and is audited with
//! ingress `phone`. The desktop-only set ([`desktop_only`]) is refused from
//! a phone both ways it loosens (403 `desktop_only`). `projects/list` rows
//! carry `masterAllows` ([`master_allows`]).
//!
//! **agent-access-signed-on-v1.** ON from a phone is a signed approval the
//! daemon verifies itself (it is the relying party for kind
//! `k2.agent.access`):
//!
//! | File | What |
//! |---|---|
//! | [`keys`] | the person's phone keys: a challenge for one desktop login, the App Attest import, list, remove |
//! | [`request_on`] | `POST /cli/agent-access/request-on`: the checks, then the payload the phone signs |
//! | [`answer`] | the phone's answer: verify, then one critical section that re-checks, burns the nonce and applies |
//! | [`tcp`] | the dispatcher's arm for these routes |
//!
//! **Turning switches on at the desktop.** Every loosening takes the person
//! present ([`presence`]); a hire or setup step never turns one on
//! ([`hire_gate`]: the agent is made with its switches off and a notice),
//! and one confirm may turn several of one agent's switches on together
//! ([`batch`], `/set` with `toggles`). The desktop-only set
//! ([`desktop_only`]: vault_manage, compute_manage and compute_operate ON,
//! the fence OFF) is never turned on from a phone, a card or a batch.
//!
//! The key store and the requests are `k2_core::approver_keys` (0344); the
//! carrier is `k2_core::approve_requests` and `/cli/approve/*`.

pub(crate) mod answer;
pub(crate) mod batch;
pub(crate) mod hire_gate;
pub(crate) mod keys;
pub(crate) mod presence;
pub(crate) mod request_on;
pub(crate) mod tcp;

#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod presence_tests;
#[cfg(test)]
mod hire_gate_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod writers_tests;

use std::collections::HashMap;

use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::permission::actions::Answerer;
use crate::sidecar_routes::{self, Caller};
use k2_core::brand::PRODUCT_NAME;

pub(crate) const SET: &str = "/cli/agent-access/set";
pub(crate) const REQUEST_ON: &str = "/cli/agent-access/request-on";

/// boot-status: the one route for all twelve switches, ON refused from
/// phones, `masterAllows` on the row.
pub const FEATURE_WRITE: &str = "agent-access-write-v1";
/// boot-status: ON from a phone by a signed approval.
pub const FEATURE_SIGNED_ON: &str = "agent-access-signed-on-v1";

/// 403 for ON from a paired phone through `/set`.
pub const PHONE_ON: &str = "phone_on_needs_signed_approval";
/// 403 for a change only the desktop makes, even for the owner.
pub const DESKTOP_ONLY: &str = "desktop_only";

pub(crate) const PHONE_ON_HINT: &str = "turning a permission ON from a phone needs a signed approval: POST /cli/agent-access/request-on {workspace, toggle, core?}, then approve it with Face ID on this phone (turning it OFF needs none)";

/// The toggles whose old routes `/set` now runs.
pub(crate) const ROUTE_TOGGLES: [&str; 5] = ["remote_instruct", "dns_manage", "mail_manage", "db_agent_create", "create_connections"];

/// An App core's name on the Agent tab.
pub(crate) fn core_label(core: &str) -> Option<&'static str> {
    Some(match core {
        "db" => "Database",
        "files" => "Files and rooms",
        "thread" => "Thread",
        "mail" => "Mail",
        "sew" => "Chat and voice",
        _ => return None,
    })
}

/// The twelve Agent-tab switches' labels, exactly the desktop's (`core`
/// names which App core for `app_core`). `None`: not one of them.
pub(crate) fn label(toggle: &str, core: Option<&str>) -> Option<String> {
    Some(match toggle {
        "remote_instruct" => "Let agents on other servers message this agent".into(),
        "dns_manage" => "Let this agent manage DNS".into(),
        "mail_manage" => "Let this agent manage hosted mail".into(),
        "db_agent_create" => "Let this agent create databases".into(),
        "apps_build" => "Build and run Apps (Beta)".into(),
        "apps_manage_full" => "Manage its Apps end to end".into(),
        "app_users" => "Let this agent manage its Apps' users".into(),
        "app_core" => format!("What its Apps may use: {}", core_label(core?)?),
        "agents_manage" => "Let this agent manage its sidecars".into(),
        "agents_hire" => "Let this agent hire agents".into(),
        "vault_manage" => "Let this agent manage server-wide secrets".into(),
        "compute" => "Let this agent use compute nodes".into(),
        "compute_operate" => "Let this agent operate compute nodes (Beta)".into(),
        "projects_manage" => format!("Let this agent manage {PRODUCT_NAME} projects"),
        "create_connections" => "Let this agent add connections".into(),
        _ => return None,
    })
}

/// A change only the desktop makes, even for the owner (the Steward's
/// ruling): vault_manage ON, compute_manage ON, compute_operate ON, the
/// folder fence OFF. (The vault send allowlist is its own route, not a
/// toggle here.) Turning any of them OFF from a phone stays a tap.
pub(crate) fn desktop_only(toggle: &str, on: bool) -> bool {
    matches!((toggle, on), ("vault_manage", true) | ("compute_manage", true) | ("compute_operate", true) | ("fence", false))
}

/// Raises that only the owner makes (Settings' rules; the handlers enforce
/// them again at the write).
pub(crate) fn owner_only_on(toggle: &str) -> bool {
    matches!(toggle, "apps_build" | "apps_manage" | "apps_manage_full" | "app_core" | "app_users")
}

fn value_of(v: &Value) -> Option<bool> {
    match v.get("value") {
        Some(Value::Bool(b)) => Some(*b),
        Some(Value::Number(n)) if n.as_i64() == Some(1) => Some(true),
        Some(Value::Number(n)) if n.as_i64() == Some(0) => Some(false),
        _ => None,
    }
}

/// The server-wide masters on right now, by toggle name: with one on, the
/// agent is allowed even while its row shows off.
pub(crate) fn master_allows() -> Vec<&'static str> {
    let s = k2_core::app_settings::load();
    let mut out = Vec::new();
    if s.allow_remote_instruct {
        out.push("remote_instruct");
    }
    if s.dns_manage_enabled {
        out.push("dns_manage");
    }
    if s.agents_can_create_connections {
        out.push("create_connections");
    }
    out
}

/// A paired phone's live login (a device session).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Phone {
    pub username: String,
    pub session_id: String,
    pub device_id: String,
}

/// The credential a TCP request carries (`?token=` or the Bearer).
pub(crate) fn presented<'a>(query: &'a str, bearer: Option<&'a str>) -> &'a str {
    crate::routes::http::extract_token(query)
        .filter(|s| !s.is_empty())
        .or_else(|| bearer.map(str::trim).filter(|s| !s.is_empty()))
        .unwrap_or("")
}

/// The phone behind a token: `Some` only for a live device session.
pub(crate) fn phone_of(token: &str) -> Option<Phone> {
    if token.is_empty() {
        return None;
    }
    k2_core::connect_users::validate_device_session_device(token)
        .map(|(username, session_id, device_id)| Phone { username, session_id, device_id })
}

fn refuse(status: u16, code: &str, hint: impl std::fmt::Display) -> CliResponse {
    crate::permission::answer::err(status, code, hint)
}

/// The login's role as the permission cards' answerer carries it.
pub(crate) fn answerer(caller: &Caller) -> Option<Answerer> {
    match caller {
        Caller::Owner => Some(Answerer::OwnerToken),
        Caller::Login { username } => Some(Answerer::Login {
            user: username.clone(),
            role: k2_core::connect_users::role_for_user(username).map(|r| r.as_wire().to_string()).unwrap_or_default(),
        }),
        _ => None,
    }
}

/// `POST /cli/agent-access/set` from the TCP door. `phone`: the caller's
/// device session, when it is a paired phone. The value is read once,
/// typed (`presence::set_body_loosenings`); a loosening goes through the
/// gate (`presence::require_for_loosening`) before any handler runs.
pub(crate) fn set_route(caller: Caller, phone: Option<Phone>, body: &[u8], ingress: &str) -> CliResponse {
    let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    // Several switches on with one confirm (`batch`).
    if v.get("toggles").is_some() {
        let from_phone = phone.is_some() && matches!(caller, Caller::Login { .. });
        return batch::set_many(caller, phone, &v, if from_phone { "phone" } else { ingress });
    }
    let toggle = v.get("toggle").and_then(Value::as_str).unwrap_or("").to_string();
    let from_phone = phone.is_some() && matches!(caller, Caller::Login { .. });
    let ingress = if from_phone { "phone" } else { ingress };
    let ws = v.get("workspace").and_then(Value::as_str).and_then(sidecar_routes::workspace_by_token);
    if let Some(ws) = ws {
        let looser = match presence::set_body_loosenings(&v, &ws.id) {
            Ok(l) => l,
            Err(r) => {
                sidecar_routes::audit("agent-access-set", &caller, &format!("refused:{} {toggle}", presence::BAD_VALUE), ingress);
                return r;
            }
        };
        let cred = presence::Credential::of_caller(&caller, phone);
        if looser.len() > 1 {
            return refuse(400, "one_loosening_per_request", "turn one App core on per request (each needs its own confirm)");
        }
        if let Some(act) = looser.first().filter(|_| cred != presence::Credential::Other) {
            let token = v.get("confirmToken").and_then(Value::as_str);
            match presence::require_for_loosening(&cred, act, presence::Proof::confirm(token)) {
                Ok(how) => sidecar_routes::audit("agent-access-presence", &caller, &format!("ok {toggle} by {how}"), ingress),
                Err(r) => {
                    let code = serde_json::from_str::<Value>(&r.body).ok().and_then(|b| b["error"]["code"].as_str().map(str::to_string)).unwrap_or_default();
                    sidecar_routes::audit("agent-access-set", &caller, &format!("refused:{code} {toggle}"), ingress);
                    return r;
                }
            }
        }
    }
    if ROUTE_TOGGLES.contains(&toggle.as_str()) {
        let r = route_toggle(&caller, &toggle, &v);
        let outcome = if r.status.starts_with("200") { format!("ok {toggle}") } else { format!("refused:{} {toggle}", r.status) };
        sidecar_routes::audit("agent-access-set", &caller, &outcome, ingress);
        return r;
    }
    sidecar_routes::handle(SET, caller, body, &HashMap::new(), ingress)
}

pub(crate) fn desktop_only_hint(toggle: &str) -> String {
    let what = match toggle {
        "vault_manage" => "turning on \"Let this agent manage server-wide secrets\"",
        "compute_manage" => "turning on \"Let this agent manage compute nodes\"",
        "compute_operate" => "turning on \"Let this agent operate compute nodes (Beta)\"",
        "fence" => "turning an agent's folder fence off",
        _ => "this change",
    };
    format!("{what} is made at the desktop only, even by the owner (Settings → Workspaces / Agents → <agent> → Permissions)")
}

/// One of [`ROUTE_TOGGLES`] through its old route's entry (that route's
/// floor and rules, its body), with `toggle` added to a 200 body.
fn route_toggle(caller: &Caller, toggle: &str, v: &Value) -> CliResponse {
    let Some(who) = answerer(caller) else {
        return refuse(403, "forbidden", "only the owner or an admin login may change agent access");
    };
    let Some(on) = value_of(v) else {
        return refuse(400, "bad_request", "value must be true or false");
    };
    let Some(ws) = v.get("workspace").and_then(Value::as_str).and_then(sidecar_routes::workspace_by_token) else {
        let named = v.get("workspace").and_then(Value::as_str).unwrap_or("");
        return refuse(404, "workspace_not_found", format!("no workspace '{named}'"));
    };
    with_toggle(write_route_toggle(&who, toggle, &ws.path, on), toggle)
}

/// The old route's write for one of [`ROUTE_TOGGLES`], as `who`.
pub(crate) fn write_route_toggle(who: &Answerer, toggle: &str, path: &str, on: bool) -> CliResponse {
    match toggle {
        "dns_manage" => crate::misc_routes::dns_manage_entry(who, path, on),
        "create_connections" => crate::misc_routes::connections_switch_entry(who, path, on),
        "mail_manage" => crate::mail_routes::mail_manage_entry(who, path, on),
        "db_agent_create" => crate::workspace_routes::agent_switch_entry(who, path, "db_agent_access", if on { "write" } else { "off" }),
        "remote_instruct" => {
            if let Err(r) = crate::permission::actions::switches::route_floor(who, "/cli/remote-instruct") {
                return r;
            }
            let p: HashMap<String, String> =
                [("project".to_string(), path.to_string()), ("enable".to_string(), if on { "1" } else { "0" }.to_string())].into_iter().collect();
            crate::misc_routes::dispatch("/cli/remote-instruct", &p).unwrap_or_else(CliResponse::not_found)
        }
        _ => refuse(400, "bad_request", format!("'{toggle}' is not a route toggle")),
    }
}

fn with_toggle(r: CliResponse, toggle: &str) -> CliResponse {
    if !r.status.starts_with("200") {
        return r;
    }
    match serde_json::from_str::<Value>(&r.body) {
        Ok(Value::Object(mut o)) => {
            o.insert("toggle".into(), json!(toggle));
            CliResponse::ok_json(Value::Object(o).to_string())
        }
        _ => r,
    }
}

/// Write one switch as `who` (its route's floor checked again with the
/// login's current role), the same handlers as `/set`. `ingress` lands on
/// the `agent-access-set` audit line.
pub(crate) fn write_switch(who: &Answerer, toggle: &str, ws: &sidecar_routes::Workspace, core: Option<&str>, on: bool, ingress: &str) -> CliResponse {
    if ROUTE_TOGGLES.contains(&toggle) {
        return with_toggle(write_route_toggle(who, toggle, &ws.path, on), toggle);
    }
    let caller = match crate::permission::actions::switches::route_floor(who, SET) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let mut body = json!({ "toggle": toggle, "workspace": ws.id, "value": on });
    if let Some(c) = core {
        body["core"] = json!(c);
    }
    sidecar_routes::handle(SET, caller, body.to_string().as_bytes(), &HashMap::new(), ingress)
}
