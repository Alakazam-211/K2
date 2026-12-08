//! N6's first owner cards (0.47.1; the owner 12-03: "an owner only step should
//! mean that you can present a card that can be answered/approved by an
//! owner"; the Kessel Steward's ruling 12-07 on `owner-card-verbs-0471.md`).
//! Three steps an agent met with "It can't be requested." until now:
//!
//! - **`agent.isolation-kernel`**: `k5 agent isolation kernel on`. On only
//!   (a tightening); no card ever turns the checks off (the Steward, Q2).
//!   Owner floor, one click: Allow runs the route's own `change(On)` as the
//!   owner who clicked ([`crate::agent_isolation_kernel::card_entry`], the
//!   `agent.isolation-layout` pattern). The 12-05 owner-check review row 23
//!   is "remove": the owner's role decides, no password.
//! - **`agent.principal principal=<login>`**: the person the asking agent
//!   acts for (`POST /cli/agent-principal/set`), for its **own** workspace
//!   only, set only (clearing stays a person's). The route's floor, an
//!   Owner or Admin, one click (12-05 row 20 "remove"). Bound to the
//!   approver (Q3): an Admin's Allow can only make the agent act for that
//!   same Admin; for anyone else it is refused and the card stays open for
//!   an Owner (or that person, if they are an Admin). Allow runs the route
//!   itself as the person who clicked, so the route's audit line names them.
//! - **`workspace.api-key`**: the asking workspace's own Anthropic API key
//!   (`POST /cli/workspace/api-key`, the owner's). A form card, like
//!   `compute.git-access-setup`: the card holds no value and takes none (an
//!   agent can't pass a key). The owner types it into K5's own form on the
//!   card, which posts it straight to that route as the owner; the route
//!   puts it in the vault. Allow is refused [`API_KEY_FORM_FIRST`] until the
//!   key is set, and a workspace that has one is "already on". The agent,
//!   the card and the Thread only ever read set or not set.

use k2_core::permission::catalog::{
    ActionSpec, Area, CardForm, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef, Undo, Wall,
    WallCoverage, WallMatch, WallMethod, Words,
};
use k2_core::permission::request::PermissionRequest;
use k2_core::{cli_name, product_name};
use serde_json::json;

use super::held::text_param;
use super::switches::applied;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::cli_response::CliResponse;

// ── agent.isolation-kernel ──────────────────────────────────────────

pub(crate) const KERNEL: &str = "agent.isolation-kernel";

pub(crate) static ISOLATION_KERNEL: ActionSpec = ActionSpec {
    id: KERNEL,
    area: Area::Box,
    params: &[],
    floor: Floor::Owner,
    direction: Direction::Tighten,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        // The card system reads a tightening as "off" ("is now off",
        // "already off"): the setting names what goes off.
        setting: "Fenced agents reaching other agents' terminals and sockets",
        what_changes: "Turn on the kernel checks for every fenced agent on this server",
        consequences: concat!(
            "For the whole server, not only {ws}: agents with the folder fence on can then open only their own terminals and Unix sockets. ",
            "Every process pays a short kernel check on each Unix connect, datagram send and terminal creation while it is on. ",
            "Turning them off stays the owner's own: ",
            cli_name!(),
            " agent isolation kernel off."
        ),
        scope: "this server",
        duration: "until the owner turns the kernel checks off",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "general", path: concat!(cli_name!(), " agent isolation kernel on|off|status (a terminal outside ", product_name!(), ")") },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: crate::agent_isolation_kernel::ROUTE,
        method: WallMethod::Post,
        params: &[],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

fn check_kernel(_ctx: &Ctx) -> Check {
    if let Err(why) = crate::agent_isolation_kernel::available() {
        return Check::Unavailable { code: "not_available", why: format!("the kernel checks aren't available on this server ({why})") };
    }
    if crate::agent_isolation_kernel::setting_on() {
        Check::AlreadyDone
    } else {
        Check::Needed
    }
}

fn apply_kernel(_ctx: &Ctx, who: &Answerer, confirm: Option<&str>) -> Applied {
    let r = crate::agent_isolation_kernel::card_entry(who, confirm);
    applied(&r, "The kernel checks are on for this server: fenced agents can open only their own terminals and Unix sockets.")
}

// ── agent.principal ─────────────────────────────────────────────────

pub(crate) const PRINCIPAL: &str = "agent.principal";

/// An Admin's Allow for another person (Q3): nothing is decided, the card
/// stays open for an Owner or the named person.
pub(crate) const PRINCIPAL_NOT_YOU: &str = "principal_not_you";

pub(crate) static AGENT_PRINCIPAL: ActionSpec = ActionSpec {
    id: PRINCIPAL,
    area: Area::Teams,
    params: &[ParamSpec { key: "principal", kind: ParamKind::Principal, required: true, list: false, choices: &[] }],
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "The person this agent acts for",
        what_changes: "Record {principal} as the person {ws} acts for",
        consequences: "The compliance report names {principal} as the person accountable for what {ws} does. An admin's Allow can only name that admin; only an owner can name someone else. Changing or clearing it later is a person's own step.",
        scope: "{ws}",
        duration: "until a person changes it",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "workspaces/{ws}", path: "Settings → Workspaces / Agents → {ws}" },
    walls: &[
        // TCP: a passport is a wrong credential on this route.
        Wall {
            matches: WallMatch::Code { status: 403, code: "wrong_credential" },
            route_prefix: crate::agent_principal::ROUTE,
            method: WallMethod::Post,
            params: &[("principal", ParamFrom::Body("/principal"))],
        },
        // The cell socket: not an agent verb, the teaching `owner_only`.
        Wall {
            matches: WallMatch::Code { status: 403, code: "owner_only" },
            route_prefix: crate::agent_principal::ROUTE,
            method: WallMethod::Post,
            params: &[("principal", ParamFrom::Body("/principal"))],
        },
    ],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

/// A login on this server by username: `(id, username)`.
fn login_of(raw: &str) -> Result<(String, String), String> {
    let username = k2_core::connect_users::normalize_username(raw).map_err(|_| format!("principal={} isn't a login's username ({} users list)", raw.trim(), cli_name!()))?;
    if k2_core::connect_users::role_for_user(&username).is_none() {
        return Err(format!("no login '{username}' on this server ({} users list)", cli_name!()));
    }
    let facts = k2_core::connect_users::chat_member_facts().map_err(|e| format!("the logins can't be read: {e}"))?;
    if let Some((id, _, _)) = facts.iter().find(|(_, u, _)| *u == username) {
        return Ok((id.clone(), username));
    }
    match k2_core::connect_users::user_uuid(&username) {
        Ok(Some(id)) if !id.is_empty() => Ok((id, username)),
        _ => Err(format!("the login '{username}' has no id yet; a person sets it in Settings")),
    }
}

/// The asking workspace's principal now (a login id), if any.
fn principal_now(ws: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT principal_login FROM projects WHERE id = ?1", [ws], |r| r.get::<_, Option<String>>(0)).ok().flatten()
}

fn check_principal(ctx: &Ctx) -> Check {
    let Some(raw) = text_param(ctx, "principal") else {
        return Check::Moved("name the login: principal=<username>".into());
    };
    match login_of(raw) {
        Ok((id, _)) if principal_now(&ctx.workspace_id).as_deref() == Some(id.as_str()) => Check::AlreadyDone,
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

fn apply_principal(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let Some(raw) = text_param(ctx, "principal") else {
        return Applied::Refused { code: "bad_params".into(), message: "the card names no login".into() };
    };
    let (_, username) = match login_of(raw) {
        Ok(x) => x,
        Err(m) => return Applied::Refused { code: "stale".into(), message: m },
    };
    let caller = match who {
        Answerer::AdminAgent(_) => return crate::admin_agent::person_only_applied(),
        Answerer::OwnerToken => crate::sidecar_routes::Caller::Owner,
        Answerer::Login { user, .. } => {
            let me = k2_core::connect_users::normalize_username(user).unwrap_or_else(|_| user.to_lowercase());
            match k2_core::connect_users::role_for_user(&me) {
                Some(k2_core::connect_users::Role::Owner) => {}
                Some(k2_core::connect_users::Role::Admin) if me == username => {}
                Some(k2_core::connect_users::Role::Admin) => {
                    return Applied::Refused {
                        code: PRINCIPAL_NOT_YOU.into(),
                        message: format!("an admin's Allow can only make the agent act for that admin, and this card names {username}; it stays open for an owner or {username}"),
                    }
                }
                _ => return Applied::Refused { code: "role_required".into(), message: "only an owner or an admin answers this card".into() },
            }
            crate::sidecar_routes::Caller::Login { username: me }
        }
    };
    let body = json!({ "workspace": ctx.workspace_id, "principal": username });
    let r = crate::agent_principal::handle(caller, true, body.to_string().as_bytes(), "permission-card");
    applied(&r, format!("{username} is recorded as the person {} acts for.", ctx.workspace_handle))
}

// ── workspace.api-key ───────────────────────────────────────────────

pub(crate) const API_KEY: &str = "workspace.api-key";
/// The route the card's form posts to (and the agent's own refused call).
pub(crate) const API_KEY_ROUTE: &str = "/cli/workspace/api-key";
pub(crate) const API_KEY_FORM: CardForm = CardForm { id: "workspace-api-key", refusal: "api_key_form_first" };
pub(crate) const API_KEY_FORM_FIRST: &str = API_KEY_FORM.refusal;
/// What `require_owner` answers a passport over TCP: a flat `error` string.
const TCP_REFUSAL: &str = "invalid or missing token";

pub(crate) static WORKSPACE_API_KEY: ActionSpec = ActionSpec {
    id: API_KEY,
    area: Area::Misc,
    params: &[],
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::Standing,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "{ws}'s Anthropic API key",
        what_changes: concat!("Set {ws}'s own Anthropic API key in ", product_name!(), "'s own form on this card"),
        consequences: "It goes straight into this server's vault; {ws} never sees it, only whether one is set. Its sessions bill that key from their next start.",
        scope: "{ws}",
        duration: concat!("until someone replaces or clears it (", cli_name!(), " workspace api-key)"),
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "workspaces/{ws}", path: concat!(cli_name!(), " workspace api-key <workspace> --key-stdin (a terminal outside ", product_name!(), ")") },
    walls: &[
        Wall { matches: WallMatch::Code { status: 403, code: TCP_REFUSAL }, route_prefix: API_KEY_ROUTE, method: WallMethod::Post, params: &[] },
        Wall { matches: WallMatch::Code { status: 403, code: "owner_only" }, route_prefix: API_KEY_ROUTE, method: WallMethod::Post, params: &[] },
    ],
    coverage: WallCoverage::Code,
    form: Some(API_KEY_FORM),
    machine_hints: &[],
};

/// Does `ws` have its own key? Reads only whether one is stored, never it.
pub(crate) fn key_set(ws: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.query_row("SELECT anthropic_api_key, anthropic_secret_ref FROM projects WHERE id = ?1", [ws], |r| {
        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?))
    })
    .map(|(plain, sref)| plain.is_some_and(|s| !s.trim().is_empty()) || sref.is_some_and(|s| !s.trim().is_empty()))
    .unwrap_or(false)
}

fn check_api_key(ctx: &Ctx) -> Check {
    if key_set(&ctx.workspace_id) {
        Check::AlreadyDone
    } else {
        Check::Needed
    }
}

/// Reached only past [`gate_answer`]; the check turns a set key into
/// "already on". Nothing here can set one: it never holds a key.
fn apply_api_key(_ctx: &Ctx, _who: &Answerer, _confirm: Option<&str>) -> Applied {
    Applied::Refused { code: API_KEY_FORM_FIRST.to_string(), message: api_key_form_words() }
}

pub(crate) fn api_key_form_words() -> String {
    concat!(
        "Set it first, in ", product_name!(), "'s own form on this card (", product_name!(),
        " on your computer or the web), or from a terminal outside ", product_name!(), ": ",
        cli_name!(), " workspace api-key <workspace> --key-stdin"
    )
    .to_string()
}

/// Allow on `workspace.api-key` before the key is set (a client without
/// the form: the phone, a terminal, an older build): refused, nothing
/// decided, the request stays open.
pub(crate) fn gate_answer(req: &PermissionRequest) -> Result<(), CliResponse> {
    if req.action != API_KEY {
        return Ok(());
    }
    if key_set(&req.workspace_id) {
        return Ok(());
    }
    Err(super::super::answer::err(409, API_KEY_FORM_FIRST, api_key_form_words()))
}

/// The form card is read on its own: never in "Allow all".
pub(crate) fn never_batched(action: &str) -> bool {
    action == API_KEY
}

/// The card's value line: set or not set, never the key.
pub(crate) fn card_values(action: &str, ctx: &Ctx) -> Vec<k2_core::permission::card::KeyValue> {
    if action != API_KEY {
        return Vec::new();
    }
    let v = if key_set(&ctx.workspace_id) { "set" } else { "not set" };
    vec![k2_core::permission::card::KeyValue { key: "key".into(), value: v.into() }]
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &ISOLATION_KERNEL, check: check_kernel, apply: apply_kernel },
        Registered { spec: &AGENT_PRINCIPAL, check: check_principal, apply: apply_principal },
        Registered { spec: &WORKSPACE_API_KEY, check: check_api_key, apply: apply_api_key },
    ]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "owner_cards_tests.rs"]
mod tests;
