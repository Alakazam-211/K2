//! Several of one agent's switches in one request (0.46.20's batch).
//!
//! `POST /cli/agent-access/set {workspace, toggles: ["agents_hire",
//! "app_core:db", …], value: true}` turns each listed switch on.
//!
//! - A person (the owner token, a login, its paired phone) passes the gate
//!   by role (0.47.0); anything else gets `person_required`. A
//!   `confirmToken` from an older client is ignored.
//! - Every switch then runs `/set`'s own write for that one switch, as that
//!   caller (its role and owner rules, its audit).
//! - Only ON: a batch never turns a switch off, and never the fence.

use serde_json::{json, Value};

use super::presence::{self, Credential, Loosening, Proof};
use super::{refuse, Phone};
use crate::cli_response::CliResponse;
use crate::sidecar_routes::{self, Caller};

/// The most switches one confirm turns on.
pub(crate) const MAX: usize = 24;
/// The binding's middle part (never a switch's name).
pub(crate) const BATCH: &str = "batch";

/// What the batch confirm binds to: the agent and exactly these switches
/// (sorted, each once).
pub(crate) fn bound(workspace_id: &str, toggles: &[String]) -> String {
    format!("{workspace_id}:{BATCH}:{}", canonical(toggles).join(","))
}

fn canonical(toggles: &[String]) -> Vec<String> {
    let mut t: Vec<String> = toggles.iter().map(|s| s.trim().to_string()).collect();
    t.sort();
    t.dedup();
    t
}

/// One listed switch: `toggle` or `app_core:<core>`.
fn item(workspace_id: &str, key: &str) -> Result<Loosening, CliResponse> {
    let (toggle, core) = match key.split_once(':') {
        Some((t, c)) => (t, Some(c)),
        None => (key, None),
    };
    if toggle == "fence" {
        return Err(refuse(400, "bad_request", "a batch turns switches on; the folder fence is turned off by itself, at the desktop"));
    }
    if (toggle == "app_core") != core.is_some() {
        return Err(refuse(400, "bad_request", format!("{key:?}: an App core is app_core:<db|files|thread|mail|sew>, and only app_core takes one")));
    }
    let known = super::label(toggle, core).is_some() || (core.is_none() && presence::label_of(toggle, None) != toggle);
    if !known {
        return Err(refuse(400, "not_a_switch", format!("{key:?} is not one of an agent's switches")));
    }
    Ok(Loosening::new(workspace_id, toggle, core))
}

fn labels(items: &[Loosening]) -> Vec<String> {
    items.iter().map(|a| presence::label_of(&a.toggle, a.core.as_deref())).collect()
}

fn confirm_required(b: &str, items: &[Loosening]) -> CliResponse {
    let what = labels(items).iter().map(|l| format!("\"{l}\"")).collect::<Vec<_>>().join(", ");
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": {
                "code": presence::CONFIRM_REQUIRED,
                "hint": format!(
                    "turning on {what} needs you present: confirm it's you once (Touch ID, your login password or the vault password; a confirm works once, for exactly these switches, within 60 seconds), then send it again with confirmToken (the confirm's action {}, bound to {b})",
                    presence::CONFIRM_ACTION
                ),
                "action": presence::CONFIRM_ACTION,
                "secretId": b,
            }
        })
        .to_string(),
    }
}

/// `/set` with `toggles`: the checks, the one confirm, then each switch's
/// own write. 200 with each switch's result once the confirm passed.
pub(crate) fn set_many(caller: Caller, phone: Option<Phone>, v: &Value, ingress: &str) -> CliResponse {
    let Some(ws) = v.get("workspace").and_then(Value::as_str).and_then(sidecar_routes::workspace_by_token) else {
        let named = v.get("workspace").and_then(Value::as_str).unwrap_or("");
        return refuse(404, "workspace_not_found", format!("no workspace '{named}'"));
    };
    if v.get("toggle").is_some() {
        return refuse(400, "bad_request", "pass toggle (one switch) or toggles (several, turned on together), not both");
    }
    if presence::strict_bool(v.get("value")) != Some(presence::Value::On) {
        return refuse(400, "bad_request", "toggles turns switches on together (value: true); turn one off with toggle");
    }
    let Some(raw) = v.get("toggles").and_then(Value::as_array) else {
        return refuse(400, "bad_request", "toggles is a list of switch names: [\"agents_hire\", \"app_core:db\", …]");
    };
    let mut keys = Vec::new();
    for t in raw {
        match t.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => keys.push(s.to_string()),
            None => return refuse(400, "bad_request", "each of toggles is a switch name"),
        }
    }
    let keys = canonical(&keys);
    if keys.is_empty() || keys.len() > MAX {
        return refuse(400, "bad_request", format!("toggles names 1 to {MAX} switches"));
    }
    let mut items = Vec::new();
    for k in &keys {
        match item(&ws.id, k) {
            Ok(a) => items.push(a),
            Err(r) => return r,
        }
    }
    let b = bound(&ws.id, &keys);
    let cred = Credential::of_caller(&caller, phone.clone());
    let act = Loosening { workspace_id: ws.id.clone(), toggle: BATCH.into(), core: Some(keys.join(",")) };
    debug_assert_eq!(act.bound(), b);
    let token = v.get("confirmToken").and_then(Value::as_str);
    if let Err(r) = presence::require_for_loosening(&cred, &act, Proof::confirm(token)) {
        let code = serde_json::from_str::<Value>(&r.body).ok().and_then(|x| x["error"]["code"].as_str().map(str::to_string)).unwrap_or_default();
        sidecar_routes::audit("agent-access-set", &caller, &format!("refused:{code} batch {}", keys.join(",")), ingress);
        return if code == presence::CONFIRM_REQUIRED { confirm_required(&b, &items) } else { r };
    }
    sidecar_routes::audit("agent-access-presence", &caller, &format!("ok batch {} by {}", keys.join(","), presence::ROLE), ingress);
    let mut results = Vec::new();
    let mut all = true;
    for (k, a) in keys.iter().zip(&items) {
        let mut one = json!({ "workspace": ws.id, "toggle": a.toggle, "value": true });
        if let Some(c) = &a.core {
            one["core"] = json!(c);
        }
        let r = super::set_route(caller.clone(), phone.clone(), one.to_string().as_bytes(), ingress);
        let ok = r.status.starts_with('2');
        all &= ok;
        let mut row = json!({ "toggle": k, "setting": presence::label_of(&a.toggle, a.core.as_deref()), "ok": ok });
        if !ok {
            let e = serde_json::from_str::<Value>(&r.body).unwrap_or_default();
            row["status"] = json!(r.status);
            row["code"] = e["error"]["code"].clone();
            row["hint"] = e["error"]["hint"].clone();
        }
        results.push(row);
    }
    CliResponse::ok_json(json!({ "ok": all, "workspace": ws.handle, "results": results }).to_string())
}

/// Tests: send a hire's `turnOnRequest` as `caller`, with the one confirm
/// a person at the desktop gives (`stamp`: `owner`, `connect:<login>`).
#[cfg(test)]
pub(crate) fn turn_on_from_answer(made: &Value, caller: Caller, stamp: &str) -> CliResponse {
    let mut body = made["turnOnRequest"]["body"].clone();
    assert!(body.is_object(), "no turnOnRequest: {made}");
    let ws = body["workspace"].as_str().and_then(sidecar_routes::workspace_by_token).unwrap_or_else(|| panic!("no agent: {made}"));
    let toggles: Vec<String> = body["toggles"].as_array().unwrap_or_else(|| panic!("{made}")).iter().map(|t| t.as_str().expect("a name").to_string()).collect();
    let b = bound(&ws.id, &toggles);
    body["confirmToken"] = json!(crate::vault::ensure_test_vault().confirm.mint(presence::CONFIRM_ACTION, Some(&b), stamp, "local-auth"));
    super::set_route(caller, None, body.to_string().as_bytes(), "tunnel")
}

/// The confirm sheet's words for a batch binding, from this server's own
/// records. `None`: not a batch binding.
pub(crate) fn confirm_reason(b: &str) -> Option<Result<String, String>> {
    let mut parts = b.splitn(3, ':');
    let (ws, mid, list) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if mid != BATCH {
        return None;
    }
    let Some(w) = sidecar_routes::workspace_by_id(ws) else {
        return Some(Err("no such agent".into()));
    };
    let mut items = Vec::new();
    for k in list.split(',').filter(|k| !k.is_empty()) {
        match item(ws, k) {
            Ok(a) => items.push(a),
            Err(_) => return Some(Err(format!("{k:?} is not a switch this server turns on with others"))),
        }
    }
    if items.is_empty() {
        return Some(Err("that batch names no switch".into()));
    }
    let what = labels(&items).iter().map(|l| format!("\"{l}\"")).collect::<Vec<_>>().join(", ");
    Some(Ok(format!("turn on {what} for {}", w.handle)))
}
