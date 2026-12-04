//! `vault.grant-compute secret=NAME node=<node> [as=env] [envName=VAR]`
//! (0.46.20, the Kessel Steward's card): an agent asks for one of its
//! owner's secrets to reach its **own** compute jobs on **one** node.
//!
//! - **The wall:** `k2 compute run --secret NAME` on a node no grant covers
//!   answers `secret_not_granted` (403, exit 3) naming the secret, the node
//!   and, when it isn't the default, the env name
//!   (`compute_secrets::not_granted`); with cards on it ends `Ask with: k2
//!   permission request vault.grant-compute node=<node> secret=NAME --why
//!   "…"` (the walls map).
//! - **What it grants:** exactly what the owner's command in that refusal
//!   grants, `k2 vault grant NAME --scope … --to compute:<ws>/<node> --as
//!   env --env-name VAR`, through `/cli/vault/grant`'s own entry
//!   ([`apply`]), never a second writer. The grantee is always the asking
//!   workspace (it is never a value); the secret is found the way `compute
//!   run` finds it (`compute_secrets::find`: the workspace's own secret by
//!   name, or a `k2v://` reference it may already name), so a name it can't
//!   use answers as a missing one.
//! - **Only a node it may use:** granted to the workspace and on its compute
//!   node list (`k2 compute allow-nodes`); else refused at the ask, with no
//!   card, and stale at the click. A node is one name: `node=` never names
//!   a workspace (`compute:<ws>/<node>`), a lane or `*`.
//! - **Who answers:** the owner only (the owner token or an Owner login),
//!   at the desktop: it sends a credential off this machine. The proof is
//!   the vault confirm bound to the request (`vault-share-service`, as
//!   `vault.grant-server` takes); a confirm the phone gave, or a paired
//!   phone answering, is refused `desktop_only` and the card stays open.
//! - **The card's words:** the secret (name and scope), the node, how it is
//!   delivered, and the secret's description. Never its value, nor anything
//!   derived from it.
//! - **Audit:** the grant route writes the vault's own `grant` row (and,
//!   for the owner token, the `vault-grant-read` line), as for the CLI's
//!   grant; this card adds one Access Audit line naming the request
//!   ([`AUDIT_EVENT`]).
//! - **Deny** changes nothing. A card whose secret is gone, whose node left
//!   the list, or whose grant is already there answers so and changes
//!   nothing.

use std::collections::HashMap;

use k2_core::compute::lane_secrets as lanes;
use k2_core::compute::store::{self, NodeRow};
use k2_core::permission::catalog::{
    ActionSpec, Area, ConfirmAction, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef,
    Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use k2_vault::{Actor, Consumer, Delivery, HumanProof, SecretStore, Selector};
use serde_json::{json, Value};

use super::held::{error_of, route_floor, text_param};
use super::vault::{caller_of, SHARE_CONFIRM};
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::compute_secrets::{self, Ask, Found};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};

/// The card's id.
pub(crate) const ACTION: &str = "vault.grant-compute";
/// `k2 vault grant NAME --scope … --to compute:<ws>/<node> --as env`.
pub(crate) const ROUTE: &str = crate::vault_routes::GRANT;
/// The refusal `compute run` answers (`k2_core::compute::proto::secret::codes::NOT_GRANTED`).
pub(crate) const WALL_CODE: &str = "secret_not_granted";
/// The Access Audit event of an Allow.
pub(crate) const AUDIT_EVENT: &str = "vault-grant-compute";
/// The one delivery a compute job takes.
pub(crate) const HOWS: [&str; 1] = ["env"];

pub(crate) static GRANT_COMPUTE: ActionSpec = ActionSpec {
    id: ACTION,
    area: Area::Vault,
    params: &[
        ParamSpec { key: "secret", kind: ParamKind::Secret, required: true, list: false, choices: &[] },
        ParamSpec { key: "node", kind: ParamKind::Node, required: true, list: false, choices: &[] },
        ParamSpec { key: "as", kind: ParamKind::Choice, required: false, list: false, choices: &HOWS },
        ParamSpec { key: "envName", kind: ParamKind::DeliveryName, required: false, list: false, choices: &[] },
    ],
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::SettingsConfirm { action: ConfirmAction::VaultShareService },
    expiry: Expiry::STANDARD,
    // `{name}`, `{from}`, `{env}` and `{effect}` are K2's own words
    // ([`with_computed`]); never a value.
    words: Words {
        setting: "Secret {name} for {ws}'s compute jobs on {node}",
        what_changes: "Let {ws}'s compute jobs on {node} get the secret {name} ({from}) as the environment variable {env}",
        consequences: "{effect}",
        scope: "{name} ({from}), for {ws}'s own compute jobs on {node} only",
        duration: "until someone removes it",
        retry: "run your job again",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "vault", path: "Settings → Vault" },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: WALL_CODE },
        route_prefix: "/cli/compute/",
        method: WallMethod::Any,
        params: &[
            ("secret", ParamFrom::Response("/error/secret")),
            ("node", ParamFrom::Response("/error/node")),
            ("envName", ParamFrom::Response("/error/envName")),
        ],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

/// What the card names, resolved now.
struct Target {
    node: NodeRow,
    found: Found,
    env: String,
}

/// `node=`: one node this workspace may use (granted to it, on its node
/// list), by the name the agent gave.
fn node_of(ctx: &Ctx) -> Result<NodeRow, String> {
    let name = text_param(ctx, "node").ok_or_else(|| format!("name the node: node=<name> ({CLI_NAME} compute nodes)"))?;
    if name.contains('/') || name.contains(':') || name == "*" {
        return Err(format!(
            "node={name}: name one compute node. This card grants only to {}'s own compute jobs, on one node: never another workspace's, a lane or every node",
            ctx.workspace_handle
        ));
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let n = store::find_node(&conn, name).filter(|n| n.state != "revoked").ok_or_else(|| format!("no compute node '{name}' ({CLI_NAME} compute nodes)"))?;
    if store::grant(&conn, &n.id, &ctx.workspace_id).is_none() {
        return Err(format!(
            "'{}' isn't granted to workspace {}, so its jobs never run there; a person grants the node first ({CLI_NAME} compute grant {} --workspace {})",
            n.name, ctx.workspace_handle, n.name, ctx.workspace_handle
        ));
    }
    if !k2_core::compute::allow::allows(&conn, &ctx.workspace_id, &n.id) {
        return Err(format!(
            "'{}' is not on workspace {}'s compute node list, so its jobs never go there and a secret can't be granted for it. Ask for the node first: {CLI_NAME} permission request compute.allow-nodes nodes={}",
            n.name, ctx.workspace_handle, n.name
        ));
    }
    drop(conn);
    if compute_on_seat(&n) {
        return Err(format!("'{}' is on one of this server's lanes: a lane's secret is granted to the lane, by a person ({CLI_NAME} study compute-shared)", n.name));
    }
    Ok(n)
}

/// A node of one of this server's active seats (CI on compute): its
/// refusal names the lane, and this card never grants one.
fn compute_on_seat(n: &NodeRow) -> bool {
    k2_core::compute::ci_enabled() && lanes::seat_book().seats_with_node(&n.id).into_iter().any(|s| s.active)
}

/// The secret as `compute run` finds it for this workspace's agent.
fn secret_of(ctx: &Ctx) -> Result<Found, String> {
    let name = text_param(ctx, "secret").ok_or_else(|| "name the secret: secret=NAME".to_string())?;
    let mut found = compute_secrets::find(&ctx.workspace_id, &ctx.workspace_handle, false, &[Ask { name: name.to_string(), env: None }]).map_err(|r| r.hint)?;
    let f = found.pop().ok_or_else(|| format!("--secret {name}: no such secret in workspace {}'s vault ({CLI_NAME} vault list)", ctx.workspace_handle))?;
    // A disabled or destroyed secret is still found by name; nothing to grant.
    let vault = crate::vault::get().map_err(|e| e.hint)?;
    match vault.meta(&Selector::Id(f.secret_id.clone()), &Actor::System("permission-card".into())) {
        Ok(m) if m.status == k2_vault::SecretStatus::Active => Ok(f),
        _ => Err(format!("{} is disabled or destroyed in workspace {}'s vault, so there is nothing to allow", f.secret_name, ctx.workspace_handle)),
    }
}

/// The env name it arrives under: `envName=`, else the vault's default
/// for the secret's name; checked as `compute run` checks it.
fn env_of(ctx: &Ctx, secret_name: &str) -> Result<String, String> {
    if let Some(a) = text_param(ctx, "as").filter(|a| !HOWS.contains(a)) {
        return Err(format!("as={a}: a compute job takes a secret as env only"));
    }
    let env = text_param(ctx, "envName").map(str::to_string).unwrap_or_else(|| k2_vault::delivery::default_env_name(secret_name));
    if let Err(e) = k2_vault::delivery::validate_env_name(&env) {
        return Err(format!("envName={env}: {}", e.hint));
    }
    if let Some(code) = k2_core::compute::proto::secret::name_refusal(&env) {
        return Err(format!("envName={env}: {code} ({PRODUCT_NAME} names, the node's own names and loader names can't be set)"));
    }
    Ok(env)
}

fn target(ctx: &Ctx) -> Result<Target, String> {
    let node = node_of(ctx)?;
    let found = secret_of(ctx)?;
    let env = env_of(ctx, &found.secret_name)?;
    Ok(Target { node, found, env })
}

/// The grant this card makes covers the node now (any env grant that
/// covers it counts: the job runs).
fn covered(ctx: &Ctx, t: &Target) -> bool {
    compute_secrets::covering(&ctx.workspace_id, &t.node, &t.found.secret_id).is_some()
}

fn check(ctx: &Ctx) -> Check {
    match target(ctx) {
        Ok(t) if covered(ctx, &t) => Check::AlreadyDone,
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

/// The description as the card may show it: one line, at most 200
/// characters, and never something that looks like a secret.
fn shown_description(d: &str) -> String {
    let one: String = d.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let one = one.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.is_empty() {
        return "It has no description.".to_string();
    }
    if crate::permission::routes::secret_shaped(&one) {
        return "Its description isn't shown here: it looks like it could hold a secret.".to_string();
    }
    let cut: String = one.chars().take(200).collect();
    let cut = if cut.chars().count() < one.chars().count() { format!("{cut}…") } else { cut };
    format!("What it's for: \"{cut}\".")
}

/// The card's computed words: the secret's own name and scope, the env
/// name, and what Allow does, with the secret's description. Read from the
/// vault and the node table, so a secret gone or re-described between the
/// ask and the click makes the card stale ([`stale_why`] says why).
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != ACTION {
        return None;
    }
    let mut out = ctx.clone();
    let ws = &ctx.workspace_handle;
    let asked = text_param(ctx, "secret").unwrap_or("").to_string();
    let node = text_param(ctx, "node").unwrap_or("").to_string();
    let (name, from, env, desc, warning) = match target(ctx) {
        Ok(t) => {
            let desc = crate::vault::get()
                .ok()
                .and_then(|v| v.meta(&Selector::Id(t.found.secret_id.clone()), &Actor::System("permission-card".into())).ok())
                .map(|m| shown_description(&m.description))
                .unwrap_or_else(|| shown_description(""));
            let warning = compute_secrets::tenant_warning(&t.node).map(|w| format!(" {w}.")).unwrap_or_default();
            (t.found.secret_name.clone(), t.found.scope_arg.clone(), t.env, desc, warning)
        }
        Err(why) => (asked.clone(), "?".to_string(), text_param(ctx, "envName").unwrap_or("?").to_string(), format!("Nothing to allow now: {why}."), String::new()),
    };
    let effect = format!(
        "{desc} Every job {ws} runs on {node} can read the value from then on, and so can anything that job runs: it leaves this computer, sealed to {node} when each job starts. Only {ws}'s own jobs, only on {node}.{warning} It stays until someone removes it: Settings → Vault, or {CLI_NAME} vault revoke {name} --scope {from} --from compute:{ws}/{node}."
    );
    out.params.insert("name".into(), json!(name));
    out.params.insert("from".into(), json!(from));
    out.params.insert("env".into(), json!(env));
    out.params.insert("node".into(), json!(node));
    out.params.insert("effect".into(), json!(effect));
    Some(out)
}

/// The macOS sheet's words for this card's confirm.
pub(crate) fn confirm_words(ctx: &Ctx) -> String {
    let ctx = with_computed(ACTION, ctx).unwrap_or_else(|| ctx.clone());
    crate::permission::present::fill("send {name} ({from}) to {ws}'s compute jobs on {node} as {env}", &ctx)
}

/// Why a click on this card is stale when its words changed since the
/// ask: the current-state check's reason (the secret is gone, the node
/// left the list), else the description changed. `None`: not this card.
pub(crate) fn stale_why(action: &str, ctx: &Ctx) -> Option<String> {
    if action != ACTION {
        return None;
    }
    Some(match check(ctx).filled() {
        Check::Moved(why) | Check::Unavailable { why, .. } => format!("{why}. Nothing changed."),
        _ => "the secret's name, scope or description changed after it was asked, so this card no longer says what Allow would do. Nothing changed; ask again.".to_string(),
    })
}

/// Is `request` (a confirm's binding) one of this card's? Its confirm is
/// made at the desktop only: the phone card is never offered for it
/// (`vault_routes::phone::desk_only`).
pub(crate) fn desk_only_confirm(action: &str, request: Option<&str>) -> bool {
    action == SHARE_CONFIRM
        && request.and_then(|id| crate::permission::store::get(id).ok().flatten()).is_some_and(|r| r.action == ACTION)
}

fn desktop_only(message: &str) -> Applied {
    Applied::Refused { code: crate::agent_access::DESKTOP_ONLY.into(), message: message.into() }
}

/// The owner, at the desktop, with the confirm bound to this request;
/// then `/cli/vault/grant`'s own entry, as that person, to
/// `compute:<the asking workspace>/<node>` with no end.
fn apply(ctx: &Ctx, who: &Answerer, token: Option<&str>) -> Applied {
    let refused = |code: &str, message: String| Applied::Refused { code: code.into(), message };
    let t = match target(ctx) {
        Ok(t) => t,
        Err(e) => return refused("stale", e),
    };
    // The owner only: an Admin's Allow leaves the card open for the owner,
    // before any confirm is spent.
    let owner = match who {
        Answerer::OwnerToken => true,
        Answerer::Login { role, .. } => role == "owner",
        Answerer::AdminAgent(_) => false,
    };
    if !owner {
        return refused(
            super::chat_cards::OWNER_IN_PERSON,
            "only the server's owner can send a secret to compute jobs; it stays open for them".into(),
        );
    }
    if crate::agent_access::presence::answer_phone().is_some() {
        return desktop_only("sending a secret to compute jobs is allowed at the desktop only (the server's own computer with Touch ID, or a terminal with your password); the card stays open there");
    }
    if let Err(r) = route_floor(ROUTE, who) {
        return r;
    }
    let Some(request) = super::super::answer::current_request() else {
        return refused("failed", "no request is being answered".into());
    };
    let Some(token) = token else {
        return refused("vault_confirm_required", "confirm it's you first".into());
    };
    let vault = match crate::vault::get() {
        Ok(v) => v,
        Err(e) => return refused(e.code, e.hint),
    };
    let stamp = who.stamp();
    let method = match vault.confirm.take(token, SHARE_CONFIRM, Some(&request), &stamp) {
        Ok(HumanProof::Confirmed { method }) => method,
        Ok(HumanProof::None) => return refused("vault_confirm_required", "confirm again".into()),
        Err(e) => return refused(e.code, e.hint),
    };
    if method == crate::vault_routes::phone::METHOD {
        return desktop_only("a confirm given on the phone doesn't send a secret to compute jobs: confirm at the desktop (Touch ID, or your password); the card stays open");
    }
    if crate::vault::workspace_id(&ctx.workspace_handle).as_deref() != Some(ctx.workspace_id.as_str()) {
        return refused("not_found", format!("{PRODUCT_NAME} can't find the workspace {} any more", ctx.workspace_handle));
    }
    let to = format!("compute:{}/{}", ctx.workspace_handle, t.node.name);
    let mut body = json!({ "id": t.found.secret_id, "to": to, "as": "env", "envName": t.env });
    if matches!(who, Answerer::OwnerToken) {
        body["confirmToken"] = json!(vault.confirm.mint(crate::vault_routes::GRANT_READ_CONFIRM_ACTION, Some(&t.found.secret_id), &stamp, &method));
    }
    let r = crate::vault_routes::handle_on(&vault, ROUTE, Ok(caller_of(who)), body.to_string().as_bytes(), &HashMap::new(), "permission-card", None);
    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    if !r.status.starts_with("200") {
        let (code, message) = error_of(&v, "vault_refused");
        return Applied::Refused { code, message };
    }
    // The route's grant is to this workspace's jobs on this node.
    let want = Consumer::compute(&ctx.workspace_id, &t.node.id);
    let made = vault.grants_to(&want).is_ok_and(|gs| gs.iter().any(|(g, _)| g.secret_id == t.found.secret_id && g.delivery == Delivery::Env));
    if !made {
        return refused("failed", format!("the grant route answered, but no grant of {} reaches {}'s jobs on {}", t.found.secret_name, ctx.workspace_handle, t.node.name));
    }
    let user = match who {
        Answerer::OwnerToken => "owner".to_string(),
        Answerer::Login { user, .. } => format!("login:{user}"),
        Answerer::AdminAgent(a) => a.stamp(),
    };
    crate::vault::auth_audit(
        AUDIT_EVENT,
        &user,
        &format!(
            "ok {} ({}) to compute:{}/{} as env envName={} card={request} via=permission-card",
            t.found.secret_name, t.found.scope_arg, ctx.workspace_handle, t.node.name, t.env
        ),
        "permission-card",
    );
    Applied::Done {
        message: format!(
            "{}'s compute jobs on {} get {} as ${} until someone removes it: run your job again ({CLI_NAME} compute run {} --secret {} -- …).",
            ctx.workspace_handle,
            t.node.name,
            t.found.secret_name,
            t.env,
            t.node.name,
            text_param(ctx, "secret").unwrap_or(&t.found.secret_name)
        ),
    }
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &GRANT_COMPUTE, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "vault_grant_compute_tests.rs"]
mod tests;
