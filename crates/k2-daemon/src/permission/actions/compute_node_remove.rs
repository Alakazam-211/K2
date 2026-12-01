//! `compute.node.remove node=` (0.46.20, Rosson): an agent asks the owner
//! on a card to take a compute node off this server's compute list, the
//! card for `k2 compute node remove <node>`.
//!
//! The route (`compute_node_remove::node_remove`) is the owner's alone and
//! refuses every agent (a compute manager too) with `owner_only`. With
//! cards on, that refusal ends with this card's Ask with: line (the
//! walls' row on `POST /cli/compute/nodes/remove`). Owner floor, one
//! click: Allow runs the route's own removal as the owner who tapped
//! (`compute_node_remove::node_remove_card`), with the same checks,
//! recorded with who asked and `via=permission-card`. Deny changes
//! nothing.
//!
//! The asked node is pinned at the ask: [`pin`] stores its id beside the
//! name (`nodeId`, never a value the agent may send). At the click a node
//! that is already removed, or was removed and added again since (a new
//! id under the same name), is stale: the card says which, and nothing is
//! removed.
//!
//! The words come from the name alone, so they hold from the ask to the
//! click. The node's facts and what it is doing now (taking jobs, paused
//! or draining; how many jobs run there and wait for it) are the card's
//! values, outside its text hash, read fresh whenever the card is drawn.

use k2_core::compute::store::{self, NodeRow};
use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef, Undo, Wall, WallCoverage,
    WallMatch, WallMethod, Words,
};
use serde_json::{json, Map, Value};

use super::held::{text_param, who_of};
use super::{Answerer, Applied, Check, Ctx, Registered};
use k2_core::brand::CLI_NAME;
use k2_core::cli_name;

/// The route this card stands in for.
pub(crate) const REMOVE_ROUTE: &str = "/cli/compute/nodes/remove";

/// The asked node's id, pinned at the ask ([`pin`]). Not a catalog param,
/// so an agent can never send it (`unknown value`).
pub(crate) const PINNED_ID: &str = "nodeId";

const PARAMS: &[ParamSpec] = &[ParamSpec { key: "node", kind: ParamKind::Node, required: true, list: false, choices: &[] }];

pub(crate) static NODE_REMOVE: ActionSpec = ActionSpec {
    id: "compute.node.remove",
    area: Area::Compute,
    params: PARAMS,
    floor: Floor::Owner,
    direction: Direction::Tighten,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "This server's compute machines",
        what_changes: "Remove {node} from this server's compute list",
        consequences: concat!(
            "Approving removes {node} from this server's compute list: no more jobs are placed on it, for any workspace. ",
            "Jobs waiting for it or running on it now are stopped and marked cancelled. ",
            "The machine itself is not wiped. To use it again, the owner adds it back (",
            cli_name!(),
            " compute node add) and confirms it on that machine."
        ),
        scope: "{node}, for every workspace on this server",
        duration: "until the owner adds it back",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "compute", path: concat!(cli_name!(), " compute node remove <node> (the owner, in a terminal outside the agent)") },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: REMOVE_ROUTE,
        method: WallMethod::Post,
        params: &[("node", ParamFrom::Body("/node"))],
    }],
    coverage: WallCoverage::PrefixOnly,
    form: None,
    machine_hints: &[],
};

/// A live (not removed) node by name or id.
fn live(conn: &rusqlite::Connection, token: &str) -> Option<NodeRow> {
    store::find_node(conn, token).filter(|n| n.state != "revoked")
}

/// At the ask, after the values are checked: pin the asked node's id
/// (`nodeId`) beside its name. Nothing for any other action, or a node
/// that isn't there (the check then refuses the ask).
pub(crate) fn pin(action: &str, values: &mut Map<String, Value>) {
    if action != NODE_REMOVE.id || !super::compute::compute_on() {
        return;
    }
    let Some(name) = values.get("node").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string) else {
        return;
    };
    let id = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        live(&conn, &name).map(|n| n.id)
    };
    if let Some(id) = id {
        values.insert(PINNED_ID.into(), json!(id));
    }
}

/// The asked node as it is now: the pinned one while it's still on the
/// list, else why the card no longer holds.
fn asked(ctx: &Ctx) -> Result<NodeRow, String> {
    let name = text_param(ctx, "node").ok_or(concat!("name the node: node=<name> (", cli_name!(), " compute nodes)"))?;
    let Some(id) = text_param(ctx, PINNED_ID) else {
        return Err(format!("no compute node '{name}' on this server ({CLI_NAME} compute nodes)"));
    };
    let h = k2_core::db::shared();
    let conn = h.lock();
    if let Some(n) = store::node_by_id(&conn, id).filter(|n| n.state != "revoked") {
        return Ok(n);
    }
    match live(&conn, name) {
        Some(now) if now.id != id => Err(format!(
            "{name} was removed and added to this server again after this was asked, and this card was for the machine that was removed. Ask again if the new {name} should go too"
        )),
        _ => Err(format!("{name} is not on this server's compute list any more: it was removed already")),
    }
}

fn check(ctx: &Ctx) -> Check {
    if !super::compute::compute_on() {
        return Check::Moved("compute nodes are off on this server".into());
    }
    match asked(ctx) {
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

/// As the owner who tapped, through the route's own removal, with the
/// asking agent recorded beside it (`askedBy`, `via=permission-card`).
fn apply(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if !super::compute::compute_on() {
        return Applied::Refused { code: "compute_off".into(), message: "compute nodes are off on this server".into() };
    }
    let n = match asked(ctx) {
        Ok(n) => n,
        Err(m) => return Applied::Refused { code: "stale".into(), message: m },
    };
    if let Err(r) = super::switches::route_floor(who, REMOVE_ROUTE) {
        return super::switches::applied(&r, "");
    }
    // The pinned id, so exactly the asked machine goes.
    let body = json!({ "node": n.id });
    let asked_by = format!("agent:{}", ctx.workspace_handle);
    match crate::compute_node_remove::node_remove_card(&who_of(who), body.to_string().as_bytes(), &asked_by) {
        Ok(v) => {
            let ended = v["jobsCancelled"].as_u64().unwrap_or(0);
            let jobs = match ended {
                0 => "no jobs were waiting or running there".to_string(),
                1 => "1 job waiting or running there was cancelled".to_string(),
                k => format!("{k} jobs waiting or running there were cancelled"),
            };
            Applied::Done { message: format!("{} is off this server's compute list now: no more jobs are placed on it; {jobs}.", n.name) }
        }
        Err(r) => Applied::Refused { code: r.code.to_string(), message: r.hint },
    }
}

/// What the node is doing now, in plain words: "taking jobs · 2 running ·
/// 1 waiting", "draining (finishing its jobs, taking no new ones) · …".
pub(crate) fn state_words(conn: &rusqlite::Connection, n: &NodeRow) -> String {
    let doing = match (n.state.as_str(), n.controller_pause.as_deref()) {
        ("pending", _) => "added, not confirmed yet".to_string(),
        (_, Some("draining")) => "draining (finishing its jobs, taking no new ones)".to_string(),
        (_, Some("paused")) => "paused (taking no new jobs)".to_string(),
        (_, Some(other)) => other.to_string(),
        _ => "taking jobs".to_string(),
    };
    let running = store::jobs_in_states(conn, &n.id, store::ACTIVE_STATES).len();
    let waiting = store::jobs_in_states(conn, &n.id, &["queued"]).len();
    let count = |k: usize, one: &str, many: &str| if k == 1 { format!("1 {one}") } else { format!("{k} {many}") };
    format!("{doing} · {} · {}", count(running, "job running", "jobs running"), count(waiting, "job waiting", "jobs waiting"))
}

/// The card's values beyond the asked name: the node by its name now with
/// its facts, and what it is doing now. Shown, not hashed.
pub(crate) fn card_values(action: &str, ctx: &Ctx) -> Vec<k2_core::permission::card::KeyValue> {
    if action != NODE_REMOVE.id {
        return Vec::new();
    }
    let Ok(n) = asked(ctx) else { return Vec::new() };
    let now = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        state_words(&conn, &n)
    };
    vec![
        k2_core::permission::card::KeyValue { key: n.name.clone(), value: super::compute::node_facts(&n) },
        k2_core::permission::card::KeyValue { key: "now".into(), value: now },
    ]
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &NODE_REMOVE, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "compute_node_remove_tests.rs"]
mod tests;
