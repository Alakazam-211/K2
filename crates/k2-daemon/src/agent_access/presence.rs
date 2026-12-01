//! One gate for loosening an agent's switches (0.46.20): a person present.
//!
//! A loosening is a switch turned ON (an App core ticked, a value other
//! than off), or the folder fence turned OFF. Every door that can loosen
//! one ([`DOORS`]) calls [`require_for_loosening`] before the write:
//!
//! | Credential | What it takes |
//! |---|---|
//! | the owner token, a person's own login (not a paired phone) | a fresh confirm: Touch ID, their login password or the vault password, within its 60 s window, once, bound to this exact change (`agent-access-on`, [`Loosening::bound`]) |
//! | a paired phone's login | a signed approval from that phone (`request-on`), never a confirm |
//! | an agent's or a shell tab's passport, an App pass, an API key | nothing: refused |
//!
//! The desktop-only set ([`super::desktop_only`]) is never loosened from a
//! phone or a permission card, only at the desktop with a confirm.
//!
//! A person's hire or setup step (a template hire, `/v1/w`, the first-run
//! Kessel setup) never turns a switch on: the agent is made with each one
//! off and the answer says which, and how to turn them on
//! (`super::hire_gate`). One confirm may turn several of one agent's
//! switches on together (`super::batch`, bound to exactly that list).
//!
//! The values are read once, typed ([`Value`]), before the gate: a value
//! that is not exactly on or off for its switch is refused, so no other
//! spelling can turn a switch on behind the check.
//!
//! This is the server's "owner presence from any login" mechanism: other
//! areas that need a person present reuse [`take_confirm`] with their own
//! action.

use serde_json::{json, Value as Json};

use super::{refuse, Phone};
use crate::cli_response::CliResponse;
use crate::permission::actions::Answerer;
use crate::sidecar_routes::Caller;
use k2_core::brand::PRODUCT_NAME;

/// The vault confirm action a loosening takes.
pub const CONFIRM_ACTION: &str = "agent-access-on";
/// The refusal while the confirm is missing or spent (every client knows it:
/// it names the action and what the confirm binds to).
pub const CONFIRM_REQUIRED: &str = "vault_confirm_required";
/// The vault's method name for a confirm given on the owner's phone (its
/// phone card).
pub(crate) const PHONE_CONFIRM_METHOD: &str = crate::vault_routes::phone::METHOD;
const PHONE_CONFIRM_HINT: &str = "a confirm given on a phone doesn't turn an agent's permission on: confirm at the computer (Touch ID, your login password or the vault password), or ask from the phone with a signed approval (POST /cli/agent-access/request-on; never for the desktop-only set)";
/// The refusal for a value that is not exactly on or off.
pub const BAD_VALUE: &str = "bad_switch_value";
/// The refusal for a credential that never loosens.
pub const NOT_A_PERSON: &str = "person_required";

/// Every route that can loosen one of an agent's switches, and how it
/// reaches the gate. A test enumerates the switch writers and fails if one
/// is not behind a door here.
// Read by the door tests (the list is the reviewed record).
#[cfg_attr(not(test), allow(dead_code))]
pub const DOORS: &[&str] = &[
    super::SET,
    "/cli/workspace/set",
    "/cli/dns-manage",
    "/cli/remote-instruct",
    "/cli/agents-create-connections",
    "/cli/mail-manage",
    "/cli/mail/config/set",
    "/cli/agents-manage-skin",
    "/cli/compute/agents/set",
    "/cli/db/create",
    // A server-wide master raised (`settings_masters_door`): every agent.
    "/cli/settings/update",
    // A person's hire or setup step (`hire_gate`): the agent is always made
    // with the switch off, and the answer says how to turn it on (one
    // confirm for the lot, `batch`, through `super::SET` above).
    crate::hire_routes::CLI_HIRE,
    "/v1/w",
    "/cli/first-run/kessel",
    // Permission cards (`permission::actions::switches`) and the signed
    // approval (`agent_access::answer`) call it in place.
];

/// Who is asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Credential {
    OwnerToken,
    /// A person's own login that is not a paired phone.
    Login { username: String },
    Phone(Phone),
    /// An agent's or a shell tab's passport, an App pass, an API key, none.
    Other,
}

impl Credential {
    pub(crate) fn of_caller(caller: &Caller, phone: Option<Phone>) -> Credential {
        match (caller, phone) {
            (Caller::Login { .. }, Some(p)) => Credential::Phone(p),
            (Caller::Login { username }, None) => Credential::Login { username: username.clone() },
            (Caller::Owner, _) => Credential::OwnerToken,
            _ => Credential::Other,
        }
    }

    pub(crate) fn of_answerer(who: &Answerer, phone: Option<Phone>) -> Credential {
        match (who, phone) {
            (Answerer::Login { .. }, Some(p)) => Credential::Phone(p),
            (Answerer::Login { user, .. }, None) => Credential::Login { username: user.clone() },
            (Answerer::OwnerToken, _) => Credential::OwnerToken,
        }
    }

    /// The vault's stamp for a person's confirm.
    pub(super) fn stamp(&self) -> Option<String> {
        match self {
            Credential::OwnerToken => Some("owner".into()),
            Credential::Login { username } => Some(format!("connect:{username}")),
            _ => None,
        }
    }
}

/// One loosening: which agent, which switch (and App core).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Loosening {
    pub workspace_id: String,
    pub toggle: String,
    pub core: Option<String>,
}

impl Loosening {
    pub(crate) fn new(workspace_id: &str, toggle: &str, core: Option<&str>) -> Loosening {
        Loosening { workspace_id: workspace_id.to_string(), toggle: toggle.to_string(), core: core.map(str::to_string) }
    }

    /// What the confirm binds to: `<workspace id>:<toggle>[:<core>]`.
    pub(crate) fn bound(&self) -> String {
        match &self.core {
            Some(c) => format!("{}:{}:{c}", self.workspace_id, self.toggle),
            None => format!("{}:{}", self.workspace_id, self.toggle),
        }
    }

    pub(super) fn on(&self) -> bool {
        self.toggle != "fence"
    }
}

/// A verified signed approval. Only `agent_access::answer` makes one, after
/// it checked the phone's signature over the bytes this server issued.
pub(crate) struct SignedApproval {
    _verified: (),
}

impl SignedApproval {
    pub(super) fn after_verify(_v: &k2_approve::verify::Verified) -> SignedApproval {
        SignedApproval { _verified: () }
    }
}

/// What the caller brings.
pub(crate) enum Proof<'a> {
    None,
    /// A confirm token minted for [`CONFIRM_ACTION`] and [`Loosening::bound`].
    Confirm(&'a str),
    /// A permission card's confirm: bound to the request being answered.
    Card { token: Option<&'a str>, request: &'a str },
    Signed(SignedApproval),
}

impl<'a> Proof<'a> {
    pub(crate) fn confirm(token: Option<&'a str>) -> Proof<'a> {
        match token.map(str::trim).filter(|t| !t.is_empty()) {
            Some(t) => Proof::Confirm(t),
            None => Proof::None,
        }
    }
}

/// The confirm a loosening takes is missing or spent: names the action and
/// the binding, so the client confirms and sends it again.
pub(crate) fn confirm_required(act: &Loosening) -> CliResponse {
    let label = super::label(&act.toggle, act.core.as_deref()).unwrap_or_else(|| act.toggle.clone());
    let what = if act.on() { format!("turning on \"{label}\"") } else { "turning an agent's folder fence off".to_string() };
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({
            "ok": false,
            "error": {
                "code": CONFIRM_REQUIRED,
                "hint": format!(
                    "{what} needs you present: confirm it's you (Touch ID, your login password or the vault password; a confirm works once, for this change, within 60 seconds), then send it again with confirmToken (the confirm's action {CONFIRM_ACTION}, bound to {}). Settings and the {PRODUCT_NAME} app ask for it",
                    act.bound()
                ),
                "action": CONFIRM_ACTION,
                "secretId": act.bound(),
            }
        })
        .to_string(),
    }
}

/// Take a person's one-use confirm for `action` bound to `bound`: the
/// method they confirmed with. Shared by every area that needs a person
/// present (the owner token included).
pub(crate) fn take_confirm(stamp: &str, action: &str, bound: &str, token: &str) -> Result<String, CliResponse> {
    let vault = crate::vault::get().map_err(|e| refuse(503, "vault_closed", format!("the vault isn't open ({}): {}", e.code, e.hint)))?;
    match vault.confirm.take(token, action, Some(bound), stamp) {
        Ok(k2_vault::HumanProof::Confirmed { method }) => Ok(method),
        _ => Err(refuse(403, CONFIRM_REQUIRED, "confirm again: a confirm works once, for this change, within 60 seconds")),
    }
}

thread_local! {
    /// The one loosening a card's gate just passed on this thread, for the
    /// in-process writer right after it (`sidecar_routes::access_entry`):
    /// a write that never went through the gate is refused there too.
    static PROVEN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// Let the in-process writer that follows write `act` once.
pub(crate) fn mark_proven(act: &Loosening) {
    let b = act.bound();
    PROVEN.with(|p| *p.borrow_mut() = Some(b));
}

/// Take the gate's pass for `act` (once). False: the gate never passed it.
pub(crate) fn take_proven(act: &Loosening) -> bool {
    let b = act.bound();
    PROVEN.with(|p| {
        let mut p = p.borrow_mut();
        let ok = p.as_deref() == Some(b.as_str());
        *p = None;
        ok
    })
}

/// The gate. `Ok`: how the person was present (`local-auth`,
/// `vault-password`, `login-password`, `signed-approval`).
pub(crate) fn require_for_loosening(cred: &Credential, act: &Loosening, proof: Proof<'_>) -> Result<String, CliResponse> {
    gate(cred, act, proof)
}

/// A card's "Always" (a standing switch after the one-off): the gate with
/// the card's own confirm. `toggle` None: the vault send allowlist (its
/// card already took the person's confirm), never from a phone. `Err`: why
/// the switch stays off.
pub(crate) fn always_gate(toggle: Option<&str>, workspace_id: &str, who: &Answerer, token: Option<&str>, request: &str) -> Result<(), String> {
    let Some(toggle) = toggle else {
        if answer_phone().is_some() {
            return Err("the vault send allowlist is changed at the desktop only (Settings → Vault)".into());
        }
        return Ok(());
    };
    let cred = Credential::of_answerer(who, answer_phone());
    let act = Loosening::new(workspace_id, toggle, None);
    require_for_loosening(&cred, &act, Proof::Card { token, request }).map(|_| mark_proven(&act)).map_err(|r| {
        serde_json::from_str::<Json>(&r.body)
            .ok()
            .and_then(|v| v["error"]["hint"].as_str().map(str::to_string))
            .unwrap_or_else(|| "it needs you present".into())
    })
}

/// An in-process write of a switch (`access_entry`): a loosening in `body`
/// must be one the gate passed on this thread.
pub(crate) fn writer_check(body: &Json) -> Result<(), CliResponse> {
    let Some(ws) = body.get("workspace").and_then(Json::as_str).and_then(crate::sidecar_routes::workspace_by_token) else {
        return Ok(());
    };
    for act in set_body_loosenings(body, &ws.id)? {
        if !take_proven(&act) {
            return Err(confirm_required(&act));
        }
    }
    Ok(())
}

fn gate(cred: &Credential, act: &Loosening, proof: Proof<'_>) -> Result<String, CliResponse> {
    let from_card = matches!(proof, Proof::Card { .. });
    // A person's hire or setup step: every switch stays off.
    if let Some(r) = super::hire_gate::in_step(cred, act) {
        return r;
    }
    // One of a batch the person just confirmed (`super::batch`): only that
    // person's own credential, only the switches the confirm named, once.
    if !from_card && super::batch::take_proven(cred, act) {
        return Ok("batch-confirm".into());
    }
    match cred {
        Credential::Other => Err(refuse(
            403,
            NOT_A_PERSON,
            "only a person turns an agent's permissions on, in Settings or from their own phone; an agent asks with a permission card",
        )),
        Credential::Phone(_) => {
            if super::desktop_only(&act.toggle, act.on()) {
                return Err(refuse(403, super::DESKTOP_ONLY, super::desktop_only_hint(&act.toggle)));
            }
            match proof {
                Proof::Signed(_) => Ok("signed-approval".into()),
                _ => Err(refuse(403, super::PHONE_ON, super::PHONE_ON_HINT)),
            }
        }
        Credential::OwnerToken | Credential::Login { .. } => {
            if from_card && super::desktop_only(&act.toggle, act.on()) {
                return Err(refuse(403, super::DESKTOP_ONLY, super::desktop_only_hint(&act.toggle)));
            }
            let stamp = cred.stamp().unwrap_or_default();
            let method = match proof {
                Proof::Confirm(t) => take_confirm(&stamp, CONFIRM_ACTION, &act.bound(), t).map_err(|r| {
                    if r.body.contains(CONFIRM_REQUIRED) {
                        confirm_required(act)
                    } else {
                        r
                    }
                }),
                Proof::Card { token: Some(t), request } => take_confirm(&stamp, CONFIRM_ACTION, request, t),
                Proof::Card { token: None, .. } | Proof::None => Err(confirm_required(act)),
                // A signed approval comes from a phone, never this credential.
                Proof::Signed(_) => Err(refuse(403, super::PHONE_ON, super::PHONE_ON_HINT)),
            }?;
            // A confirm given on a phone (the vault's phone card) never turns
            // a switch on: from a phone it takes a signed approval, and the
            // desktop-only set never goes on from a phone at all.
            if method == PHONE_CONFIRM_METHOD {
                return Err(refuse(403, super::PHONE_ON, PHONE_CONFIRM_HINT));
            }
            Ok(method)
        }
    }
}

// ── typed values (read once, before the gate) ───────────────────────

/// A switch value, read once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Value {
    On,
    Off,
}

/// A strict on/off: JSON true/false or 1/0, nothing else.
pub(crate) fn strict_bool(v: Option<&Json>) -> Option<Value> {
    match v {
        Some(Json::Bool(true)) => Some(Value::On),
        Some(Json::Bool(false)) => Some(Value::Off),
        Some(Json::Number(n)) if n.as_i64() == Some(1) => Some(Value::On),
        Some(Json::Number(n)) if n.as_i64() == Some(0) => Some(Value::Off),
        _ => None,
    }
}

pub(crate) fn bad_value(what: &str) -> CliResponse {
    refuse(400, BAD_VALUE, format!("{what} must be true or false"))
}

/// What a `/cli/agent-access/set` body asks: the loosenings it makes (one,
/// or one per App core ticked) and whether it loosens at all. A value that
/// is not exactly on or off is refused here, before any handler reads it.
pub(crate) fn set_body_loosenings(v: &Json, workspace_id: &str) -> Result<Vec<Loosening>, CliResponse> {
    let toggle = v.get("toggle").and_then(Json::as_str).unwrap_or("");
    if toggle == "app_core" {
        if let Some(cores) = v.get("cores") {
            let Some(cores) = cores.as_object() else {
                return Err(bad_value("cores"));
            };
            let mut out = Vec::new();
            for (core, val) in cores {
                match strict_bool(Some(val)) {
                    Some(Value::On) => out.push(Loosening::new(workspace_id, toggle, Some(core))),
                    Some(Value::Off) => {}
                    None => return Err(bad_value(&format!("cores.{core}"))),
                }
            }
            return Ok(out);
        }
        let core = v.get("core").and_then(Json::as_str);
        return match strict_bool(v.get("value")) {
            Some(Value::On) => Ok(vec![Loosening::new(workspace_id, toggle, core)]),
            Some(Value::Off) => Ok(Vec::new()),
            None => Err(bad_value("value")),
        };
    }
    match (toggle, strict_bool(v.get("value"))) {
        (_, None) => Err(bad_value("value")),
        ("fence", Some(Value::Off)) => Ok(vec![Loosening::new(workspace_id, toggle, None)]),
        ("fence", Some(Value::On)) => Ok(Vec::new()),
        (_, Some(Value::On)) => Ok(vec![Loosening::new(workspace_id, toggle, None)]),
        (_, Some(Value::Off)) => Ok(Vec::new()),
    }
}

/// The `/cli/workspace/set` agent switches and how each one's value reads.
/// Every field of `workspace_routes::AGENT_SWITCH_FIELDS` is here (a test
/// keeps them equal).
pub(crate) const WORKSPACE_SET_SWITCHES: &[(&str, &str)] = &[
    ("dns_manage_enabled", "dns_manage"),
    ("agents_can_create_connections", "create_connections"),
    ("mail_agent_send", "mail_agent_send"),
    ("db_agent_access", "db_agent_create"),
    ("allow_remote_instruct", "remote_instruct"),
    ("api_skip_permissions", "api_skip_permissions"),
    ("wiki_public_chat", "wiki_public_chat"),
];

/// One `/cli/workspace/set` switch field's value: on, off, or refused.
/// `db_agent_access` is off only as "off"; `mail_agent_send` only as "off";
/// every other field is a strict on/off (also "1"/"0", the form the CLI
/// writes).
pub(crate) fn workspace_field_value(field: &str, v: &Json) -> Result<Value, CliResponse> {
    match field {
        "db_agent_access" => match v.as_str() {
            Some("off") => Ok(Value::Off),
            Some("read" | "write") => Ok(Value::On),
            _ => Err(refuse(400, BAD_VALUE, "db_agent_access must be \"off\", \"read\" or \"write\"")),
        },
        "mail_agent_send" => match v.as_str() {
            Some("off") => Ok(Value::Off),
            Some("approval" | "on") => Ok(Value::On),
            _ => Err(refuse(400, BAD_VALUE, "mail_agent_send must be \"off\", \"approval\" or \"on\"")),
        },
        _ => match v {
            Json::String(s) if s == "1" => Ok(Value::On),
            Json::String(s) if s == "0" => Ok(Value::Off),
            other => strict_bool(Some(other)).ok_or_else(|| bad_value(field)),
        },
    }
}

/// The door for `POST /cli/workspace/set`: each agent switch field read
/// once; at most one loosening per request, behind the gate.
pub(crate) fn workspace_set_door(cred: &Credential, body: &[u8], run: impl FnOnce() -> CliResponse) -> CliResponse {
    let Ok(v) = serde_json::from_slice::<Json>(body) else { return run() };
    let fields = v.get("fields").and_then(Json::as_object);
    let mut looser: Vec<&str> = Vec::new();
    for (field, toggle) in WORKSPACE_SET_SWITCHES {
        let Some(val) = fields.and_then(|f| f.get(*field)) else { continue };
        match workspace_field_value(field, val) {
            Ok(Value::On) => looser.push(toggle),
            Ok(Value::Off) => {}
            Err(r) => return r,
        }
    }
    let Some(toggle) = looser.first() else { return run() };
    if looser.len() > 1 {
        return refuse(400, "one_loosening_per_request", "turn one switch on per request (each needs its own confirm)");
    }
    let project = v.get("project").and_then(Json::as_str).unwrap_or("");
    let Some(ws) = crate::sidecar_routes::workspace_by_token(project) else { return run() };
    let token = v.get("confirmToken").and_then(Json::as_str);
    match require_for_loosening(cred, &Loosening::new(&ws.id, toggle, None), Proof::confirm(token)) {
        Ok(_) => run(),
        Err(r) => r,
    }
}

/// The credential of a TCP request, with its paired phone when it is one.
pub(crate) fn credential_from_tcp(path: &str, query: &str, bearer: Option<&str>, owner_token: &str) -> Credential {
    let caller = crate::sidecar_routes::caller_from_tcp(path, query, bearer, owner_token);
    let phone = super::phone_of(super::presented(query, bearer));
    Credential::of_caller(&caller, phone)
}

/// The routes [`query_door`] stands in front of.
pub(crate) fn is_query_door(path: &str) -> bool {
    matches!(path, "/cli/dns-manage" | "/cli/remote-instruct" | "/cli/agents-create-connections")
}

/// `POST /cli/dns-manage|remote-instruct|agents-create-connections
/// ?project=&enable=[&confirmToken=]`: the gate, then the route's own arm.
pub(crate) fn query_door(cred: &Credential, path: &str, params: &std::collections::HashMap<String, String>) -> CliResponse {
    let get = |k: &str| params.get(k).map(String::as_str);
    route_door(cred, path, get("project"), get("enable"), get("confirmToken"), || crate::cli::dispatch(path, params))
}

/// `POST /cli/mail-manage {project, enable, confirmToken?}`.
pub(crate) fn mail_manage_door(cred: &Credential, body: &[u8], run: impl FnOnce() -> CliResponse) -> CliResponse {
    let v: Json = serde_json::from_slice(body).unwrap_or(Json::Null);
    let enable = body_enable(&v);
    let project = v.get("project").and_then(Json::as_str);
    route_door(cred, "/cli/mail-manage", project, enable, v.get("confirmToken").and_then(Json::as_str), run)
}

/// A JSON body's `enable`, strictly: true/false, 1/0 or "1"/"0".
fn body_enable(v: &Json) -> Option<&str> {
    match v.get("enable") {
        Some(Json::Bool(true)) => Some("1"),
        Some(Json::Bool(false)) => Some("0"),
        Some(Json::Number(n)) if n.as_i64() == Some(1) => Some("1"),
        Some(Json::Number(n)) if n.as_i64() == Some(0) => Some("0"),
        Some(Json::String(s)) if s == "1" || s == "0" => Some(s.as_str()),
        _ => None,
    }
}

/// `POST /cli/agents-manage-skin {project, enable, confirmToken?}`: the
/// owner's wrapper for "Build and run Apps".
pub(crate) fn skin_build_door(cred: &Credential, body: &[u8], run: impl FnOnce() -> CliResponse) -> CliResponse {
    let v: Json = serde_json::from_slice(body).unwrap_or(Json::Null);
    let project = v.get("project").and_then(Json::as_str);
    route_door(cred, "/cli/agents-manage-skin", project, body_enable(&v), v.get("confirmToken").and_then(Json::as_str), run)
}

/// A database create's `access` (`/cli/db/create`, `/v1/w/<ws>/db`):
/// raising the agent's database access above what it has is a loosening,
/// for an Owner or Admin, with the person's confirm (`confirmToken`,
/// `<workspace id>:db_agent_create`). `Ok` lets the create run.
pub(crate) fn db_access_raise(cred: &Credential, workspace_path: &str, access: Option<&str>, token: Option<&str>) -> Result<(), CliResponse> {
    let rank = |v: &str| match v {
        "write" => 2,
        "read" => 1,
        _ => 0,
    };
    let Some(want) = access.map(str::trim).filter(|a| rank(a) > 0) else { return Ok(()) };
    if rank(want) <= rank(&k2_core::workspace::settings::db_agent_access_for_path(workspace_path)) {
        return Ok(());
    }
    let Some(ws) = crate::sidecar_routes::workspace_by_token(workspace_path) else { return Ok(()) };
    if let Credential::Login { username } = cred {
        let admin = matches!(k2_core::connect_users::role_for_user(username), Some(k2_core::connect_users::Role::Owner | k2_core::connect_users::Role::Admin));
        if !admin {
            return Err(refuse(403, "role_required", "raising an agent's database access is an Owner's or Admin's (Settings → Workspaces / Agents → <agent> → Permissions)"));
        }
    }
    require_for_loosening(cred, &Loosening::new(&ws.id, "db_agent_create", None), Proof::confirm(token)).map(|_| ())
}

/// `/cli/compute/agents/set`: turning an agent's compute on (`on`) is a
/// loosening, so the gate, its refusal in the compute routes' own shape.
/// Turning it off passes.
pub(crate) fn compute_agents_gate(who: &crate::compute_routes::Who, workspace_id: &str, on: bool, token: Option<&str>) -> Result<(), crate::compute_routes::Refusal> {
    if !on {
        return Ok(());
    }
    let cred = super::hire_gate::credential_of(who);
    require_for_loosening(&cred, &Loosening::new(workspace_id, "compute", None), Proof::confirm(token)).map(|_| ()).map_err(compute_refusal)
}

/// The loosening gate's refusal as the compute routes' `Refusal`.
fn compute_refusal(r: CliResponse) -> crate::compute_routes::Refusal {
    let v: Json = serde_json::from_str(&r.body).unwrap_or_default();
    let code: &'static str = match v["error"]["code"].as_str().unwrap_or_default() {
        c if c == CONFIRM_REQUIRED => CONFIRM_REQUIRED,
        c if c == NOT_A_PERSON => NOT_A_PERSON,
        c if c == BAD_VALUE => BAD_VALUE,
        c if c == super::PHONE_ON => super::PHONE_ON,
        c if c == super::DESKTOP_ONLY => super::DESKTOP_ONLY,
        _ => "refused",
    };
    let status = r.status.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(403);
    let mut extra = serde_json::Map::new();
    for k in ["action", "secretId"] {
        if let Some(x) = v["error"].get(k) {
            extra.insert(k.to_string(), x.clone());
        }
    }
    crate::compute_routes::Refusal { code, status, hint: v["error"]["hint"].as_str().unwrap_or_default().to_string(), extra: (!extra.is_empty()).then_some(extra) }
}

/// The `/cli/db/*` POST door: `/cli/db/create` through [`db_create_door`],
/// every other path straight to `run`.
pub(crate) fn sql_post_door(cred: &Credential, path: &str, body: &[u8], run: impl FnOnce() -> CliResponse) -> CliResponse {
    if path == "/cli/db/create" {
        db_create_door(cred, body, run)
    } else {
        run()
    }
}

/// `POST /cli/db/create {project, access?, confirmToken?}`: an `access`
/// raise goes through [`db_access_raise`] before the create runs.
pub(crate) fn db_create_door(cred: &Credential, body: &[u8], run: impl FnOnce() -> CliResponse) -> CliResponse {
    let v: Json = serde_json::from_slice(body).unwrap_or(Json::Null);
    let access = ["access", "dbAccess", "db_access"].iter().find_map(|k| v.get(*k).and_then(Json::as_str));
    let Some(path) = v.get("project").and_then(Json::as_str).and_then(crate::sidecar_routes::workspace_by_token).map(|w| w.path) else {
        return run();
    };
    match db_access_raise(cred, &path, access, v.get("confirmToken").and_then(Json::as_str)) {
        Ok(()) => run(),
        Err(r) => r,
    }
}

/// What a server-wide master's confirm binds to: `server:<settings key>`.
pub(crate) const SERVER: &str = "server";

/// The server-wide masters `/cli/settings/update` writes: with one on, every
/// agent on the server has that power (`super::master_allows`), so turning
/// one on is a loosening like an agent's own switch (0.46.20).
pub(crate) const MASTERS: &[&str] = &["dnsManageEnabled", "agentsCanCreateConnections", "allowRemoteInstruct", "mailAgentSend"];

/// How far a master lets agents go: 0 off; `mailAgentSend` is 1 for
/// `approval`, 2 for `on`.
fn master_rank(key: &str, v: &Json) -> Result<u8, CliResponse> {
    if key == "mailAgentSend" {
        return match v.as_str() {
            Some("off") => Ok(0),
            Some("approval") => Ok(1),
            Some("on") => Ok(2),
            _ => Err(refuse(400, BAD_VALUE, "mailAgentSend must be \"off\", \"approval\" or \"on\"")),
        };
    }
    match v {
        Json::Bool(b) => Ok(u8::from(*b)),
        _ => Err(bad_value(key)),
    }
}

/// A master's rank on this server now.
fn master_rank_now(key: &str) -> u8 {
    let s = k2_core::app_settings::load();
    match key {
        "dnsManageEnabled" => u8::from(s.dns_manage_enabled),
        "agentsCanCreateConnections" => u8::from(s.agents_can_create_connections),
        "allowRemoteInstruct" => u8::from(s.allow_remote_instruct),
        _ => match s.mail_agent_send.as_str() {
            "on" => 2,
            "approval" => 1,
            _ => 0,
        },
    }
}

/// The door for `POST /cli/settings/update`: a master raised above what it
/// is now takes the person present (`confirmToken`, bound to
/// `server:<key>`), one per request; never from a paired phone (there is
/// no signed approval for a master: the desktop only). Lowering one, and
/// every other key, runs as before. `run` gets the body without
/// `confirmToken` (never a setting).
pub(crate) fn settings_masters_door(cred: &Credential, body: &[u8], run: impl FnOnce(&[u8]) -> CliResponse) -> CliResponse {
    let Ok(mut v) = serde_json::from_slice::<Json>(body) else { return run(body) };
    let token = v.as_object_mut().and_then(|o| o.remove("confirmToken"));
    let clean = v.to_string();
    let run = move || run(clean.as_bytes());
    let mut raising: Vec<&str> = Vec::new();
    for key in MASTERS {
        let Some(val) = v.get(*key) else { continue };
        match master_rank(key, val) {
            Ok(rank) if rank > master_rank_now(key) => raising.push(key),
            Ok(_) => {}
            Err(r) => return r,
        }
    }
    let Some(key) = raising.first().copied() else { return run() };
    if raising.len() > 1 {
        return refuse(400, "one_loosening_per_request", "turn one server-wide master on per request (each needs its own confirm)");
    }
    match master_gate(cred, key, token.as_ref().and_then(Json::as_str)) {
        Ok(()) => run(),
        Err(r) => r,
    }
}

/// Raising server-wide master `key`: never from a paired phone (the desktop
/// only), else the person present (bound to `server:<key>`).
fn master_gate(cred: &Credential, key: &str, token: Option<&str>) -> Result<(), CliResponse> {
    if matches!(cred, Credential::Phone(_)) {
        let label = label_of(key, None);
        return Err(refuse(
            403,
            super::DESKTOP_ONLY,
            format!("turning on \"{label}\" gives it to every agent on this server: it is made at the desktop only (Settings, with your confirm)"),
        ));
    }
    require_for_loosening(cred, &Loosening::new(SERVER, key, None), Proof::confirm(token)).map(|_| ())
}

/// `POST /cli/mail/config/set {workspace, agentSend, confirmToken?}`:
/// `agentSend` other than "off" turns "Let this agent send email" on, and
/// `defaults.agentSend` raised above the server's default is the
/// server-wide master `mailAgentSend` (the same door as
/// `/cli/settings/update`, `settings_masters_door`). One per request.
/// Every other mail path, and this one without either, runs as before.
pub(crate) fn mail_config_door(cred: &Credential, path: &str, body: &[u8], run: impl FnOnce() -> CliResponse) -> CliResponse {
    if path != "/cli/mail/config/set" {
        return run();
    }
    let v: Json = serde_json::from_slice(body).unwrap_or(Json::Null);
    let token = v.get("confirmToken").and_then(Json::as_str);
    let default_raised = match v.get("defaults").and_then(|d| d.get("agentSend")) {
        None => false,
        Some(m) => match master_rank(MAIL_MASTER, m) {
            Ok(rank) => rank > master_rank_now(MAIL_MASTER),
            Err(r) => return r,
        },
    };
    let agent: Option<Loosening> = match v.get("agentSend") {
        None => None,
        Some(mode) => match workspace_field_value("mail_agent_send", mode) {
            Ok(Value::Off) => None,
            Err(r) => return r,
            Ok(Value::On) => v
                .get("workspace")
                .and_then(Json::as_str)
                .and_then(crate::sidecar_routes::workspace_by_token)
                .map(|ws| Loosening::new(&ws.id, "mail_agent_send", None)),
        },
    };
    let gate = match (default_raised, agent) {
        (true, Some(_)) => {
            return refuse(400, "one_loosening_per_request", "turn the server's default and one agent's sending on in two requests (each needs its own confirm)")
        }
        (true, None) => master_gate(cred, MAIL_MASTER, token),
        (false, Some(act)) => require_for_loosening(cred, &act, Proof::confirm(token)).map(|_| ()),
        (false, None) => Ok(()),
    };
    match gate {
        Ok(()) => run(),
        Err(r) => r,
    }
}

/// The server-wide default for agent email, as `/cli/settings/update` names it.
const MAIL_MASTER: &str = "mailAgentSend";

/// Turning compute sharing on, `POST /cli/compute/share/settings/set` with
/// `{"byAssign": true}` (`share_by_assign`) or `{"offersIn": true}`
/// (`share_offers_in`): the owner's own confirm at the desktop, like the
/// server-wide masters. Its confirm is `compute-trust` bound to
/// `share-switch:<keys>`; this keys on that binding, so the rule holds
/// wherever the route takes it. Turning either off takes no confirm.
pub const SHARE_SWITCH_BOUND: &str = "share-switch:";
/// Accepting another server's compute-share offer (the owner's, with the
/// desktop confirm): `compute-trust` bound to `share-accept:<offer id>`.
pub const SHARE_ACCEPT_BOUND: &str = "share-accept:";

/// The `compute-trust` bindings that are made at the desktop only.
pub const DESK_ONLY_BOUNDS: [&str; 2] = [SHARE_SWITCH_BOUND, SHARE_ACCEPT_BOUND];

/// Is `bound` one of [`DESK_ONLY_BOUNDS`]?
pub fn desk_only_bound(bound: &str) -> bool {
    DESK_ONLY_BOUNDS.iter().any(|p| bound.starts_with(p))
}

/// `compute_trust::take_confirm`'s check for [`DESK_ONLY_BOUNDS`]: never
/// from a paired phone, and never with a confirm the phone gave (`method`,
/// once the token is taken). Any other binding passes.
pub(crate) fn share_switch_desk(who: &crate::compute_routes::Who, bound: &str, method: Option<&str>) -> Result<(), crate::compute_routes::Refusal> {
    let phone = matches!(super::hire_gate::credential_of(who), Credential::Phone(_)) || method == Some(PHONE_CONFIRM_METHOD);
    if !desk_only_bound(bound) || !phone {
        return Ok(());
    }
    Err(crate::compute_routes::no(
        super::DESKTOP_ONLY,
        403,
        "turning compute sharing on, or accepting a compute-share offer, is made at the desktop only (the server's own Mac with Touch ID, or a terminal with your login or the vault password); a phone can turn sharing off",
    ))
}

thread_local! {
    /// The paired phone answering a permission card, when it is one (the
    /// dispatcher tags it on the card answer's request).
    static ANSWER_PHONE: std::cell::RefCell<Option<Phone>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with the card answer's phone tagged.
pub(crate) fn with_answer_phone<T>(phone: Option<Phone>, f: impl FnOnce() -> T) -> T {
    let before = ANSWER_PHONE.with(|c| c.replace(phone));
    let out = f();
    ANSWER_PHONE.with(|c| *c.borrow_mut() = before);
    out
}

/// The phone answering the card being applied, if one is.
pub(crate) fn answer_phone() -> Option<Phone> {
    ANSWER_PHONE.with(|c| c.borrow().clone())
}

/// The door for the four switch routes that take `?project=&enable=`
/// (`/cli/dns-manage`, `/cli/remote-instruct`, `/cli/agents-create-
/// connections`) or a `{project, enable}` body (`/cli/mail-manage`).
/// `enable` must be exactly 1/0 (or true/false).
pub(crate) fn route_door(cred: &Credential, path: &str, project: Option<&str>, enable: Option<&str>, token: Option<&str>, run: impl FnOnce() -> CliResponse) -> CliResponse {
    let toggle = match path {
        "/cli/dns-manage" => "dns_manage",
        "/cli/remote-instruct" => "remote_instruct",
        "/cli/agents-create-connections" => "create_connections",
        "/cli/mail-manage" => "mail_manage",
        "/cli/agents-manage-skin" => "apps_build",
        _ => return run(),
    };
    let on = match enable.map(str::trim) {
        Some("1" | "true") => true,
        Some("0" | "false") => false,
        _ => return bad_value("enable"),
    };
    if !on {
        return run();
    }
    let Some(ws) = project.and_then(crate::sidecar_routes::workspace_by_token) else { return run() };
    match require_for_loosening(cred, &Loosening::new(&ws.id, toggle, None), Proof::confirm(token)) {
        Ok(_) => run(),
        Err(r) => r,
    }
}

/// The confirm sheet's words for [`CONFIRM_ACTION`], from this server's own
/// records, never the client's label. `bound` is `<workspace>:<toggle>
/// [:<core>]` or a permission request id.
pub fn confirm_reason(action: &str, bound: Option<&str>) -> Option<Result<String, String>> {
    if action == super::keys::ENROL_CONFIRM {
        // `<login>:<device id>`: one of that login's paired phones.
        let (login, device) = bound.unwrap_or("").trim().split_once(':').unwrap_or(("", ""));
        let phone = k2_core::connect_users::device_sessions(Some(login)).ok().and_then(|v| v.into_iter().find(|d| d.device_id == device));
        return Some(match phone {
            Some(p) => Ok(format!("enrol the approver keys of phone \"{}\" for {login}", p.name)),
            None => Err("that phone isn't paired to that login".into()),
        });
    }
    if action != CONFIRM_ACTION {
        return None;
    }
    let b = bound.unwrap_or("").trim();
    if let Some(r) = super::batch::confirm_reason(b) {
        return Some(r);
    }
    if let Some(r) = crate::permission::store::get(b).ok().flatten().or_else(|| crate::permission::store::get_by_display_id(b).ok().flatten()) {
        if !r.is_answerable() {
            return Some(Err("that card isn't waiting for an answer".into()));
        }
        let ctx = crate::permission::present::ctx_of(&r);
        return Some(Ok(crate::permission::present::fill("{what}", &ctx)));
    }
    let mut parts = b.splitn(3, ':');
    let (ws, toggle, core) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next());
    if ws == SERVER && MASTERS.contains(&toggle) && core.is_none() {
        return Some(Ok(format!("turn on \"{}\" for every agent on this server", label_of(toggle, None))));
    }
    let Some(w) = crate::sidecar_routes::workspace_by_id(ws) else {
        return Some(Err("no such agent".into()));
    };
    if toggle == "fence" {
        return Some(Ok(format!("turn off the folder fence of {}", w.handle)));
    }
    let label = super::label(toggle, core).or_else(|| known_switch(toggle).map(str::to_string));
    Some(match label {
        Some(l) => Ok(format!("turn on \"{l}\" for {}", w.handle)),
        None => Err(format!("{toggle:?} is not a switch this server confirms")),
    })
}

/// A switch's words for a person: its label, else the toggle itself.
pub(super) fn label_of(toggle: &str, core: Option<&str>) -> String {
    super::label(toggle, core).or_else(|| known_switch(toggle).map(str::to_string)).unwrap_or_else(|| toggle.to_string())
}

/// Switches outside the twelve that still loosen through the same gate.
fn known_switch(toggle: &str) -> Option<&'static str> {
    Some(match toggle {
        // The server-wide masters (`/cli/settings/update`, `MASTERS`).
        "dnsManageEnabled" => "Let agents manage DNS (every agent on this server)",
        "agentsCanCreateConnections" => "Let agents add connections (every agent on this server)",
        "allowRemoteInstruct" => "Let agents on other servers message agents here (every agent on this server)",
        "mailAgentSend" => "Let agents send email (the server-wide default)",
        "compute_manage" => "Let this agent manage compute nodes",
        "chat_manage" => "Manage chat and voice",
        "chat_refresh" => "Let this agent refresh its pinned chat",
        "gardens_manage" => "Manage Gardens and data sources",
        "db_upgrade" => "Let this agent manage Postgres versions",
        "permission_cards" => "Can ask for permission cards",
        // Card tiers (0339): the agent's general-tier switch.
        "general_cards" => "Can ask its person",
        "sim" => "Allow mobile devices",
        "desktop" => "Allow a virtual desktop",
        "org_chart_manage" => "Manage the org chart",
        "voice_transcripts" => "Read call transcripts",
        "apps_manage" => "Build and run Apps (Beta)",
        "apps_open" => "and publish open Apps",
        "app_review" => "App review",
        "mail_agent_send" => "Let this agent send email",
        "api_skip_permissions" => "Skip the agent's own permission prompts",
        "wiki_public_chat" => "Let the public wiki chat",
        _ => return None,
    })
}
