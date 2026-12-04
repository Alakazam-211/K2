//! Compute join links' two cards (prd-compute-join-links-v1 §6, 0.47.1).
//!
//! - `compute.join-link.create [uses=] [expires=] [label=] [os=]`: an agent
//!   asks the owner for a join link. The route is the owner's alone (every
//!   passport, a compute manager too, gets `owner_only`); with cards on,
//!   that refusal ends with this card's Ask with: line. Allow makes the
//!   link as the owner who tapped (never pre-approved) and hands its line
//!   to THAT person only, once (`forYou`, like a password reset's reveal):
//!   the agent and the card never see the code. It needs a client that can
//!   show it (`reveal`), never the phone or a terminal answer, and is never
//!   batched under "Allow all".
//! - `compute.join.approve nodes=`: an agent asks the owner to approve
//!   machines that joined by a link. The machines are pinned by id at the
//!   ask ([`pin`]); at the click one that was approved, removed or added
//!   again since is skipped, with why.

use k2_core::compute::join_links as jl;
use k2_core::compute::store;
use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef, Undo, Wall, WallCoverage,
    WallMatch, WallMethod, Words,
};
use serde_json::{json, Map, Value};

use super::held::{text_param, who_of};
use super::{Answerer, Applied, Check, Ctx, Registered};
use k2_core::cli_name;

pub(crate) const CREATE_ROUTE: &str = crate::compute_join_links::CREATE;
pub(crate) const APPROVE_ROUTE: &str = crate::compute_join_links::APPROVE;

/// The asked machines' ids, pinned at the ask. Not a catalog param, so an
/// agent can never send it.
pub(crate) const PINNED_IDS: &str = "nodeIds";

/// How long the line stays on the approver's screen.
pub(crate) const REVEAL_SECS: i64 = 120;

const CREATE_PARAMS: &[ParamSpec] = &[
    ParamSpec { key: "uses", kind: ParamKind::Text, required: false, list: false, choices: &[] },
    ParamSpec { key: "expires", kind: ParamKind::Text, required: false, list: false, choices: &[] },
    ParamSpec { key: "label", kind: ParamKind::Text, required: false, list: false, choices: &[] },
    ParamSpec { key: "os", kind: ParamKind::Choice, required: false, list: false, choices: &["linux", "macos"] },
];

const SETTINGS: SettingsRef = SettingsRef { page: "compute", path: concat!(cli_name!(), " compute join-link create (the owner, in a terminal outside the agent)") };

pub(crate) static JOIN_LINK_CREATE: ActionSpec = ActionSpec {
    id: crate::compute_join_links::CREATE_CARD,
    area: Area::Compute,
    params: CREATE_PARAMS,
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "This server's compute machines",
        what_changes: "Make a join link that lets machines ask to become this server's compute nodes",
        consequences: concat!(
            "Approving makes a reusable join link and shows its one-line command to you only, once: {ws} never sees it. ",
            "Each machine that runs the line asks to join and waits for your approval before it takes any job. ",
            "Anyone you give the line to can ask with it until it is used up or expires; you can turn it off any time (",
            cli_name!(),
            " compute join-link revoke)."
        ),
        scope: "this server's compute machines",
        duration: "until it is used up, expires or is turned off",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: CREATE_ROUTE,
        method: WallMethod::Post,
        params: &[
            ("uses", ParamFrom::Body("/uses")),
            ("expires", ParamFrom::Body("/expires")),
            ("label", ParamFrom::Body("/label")),
            ("os", ParamFrom::Body("/os")),
        ],
    }],
    coverage: WallCoverage::PrefixOnly,
    form: None,
    machine_hints: &[],
};

const APPROVE_PARAMS: &[ParamSpec] = &[ParamSpec { key: "nodes", kind: ParamKind::Node, required: true, list: true, choices: &[] }];

pub(crate) static JOIN_APPROVE: ActionSpec = ActionSpec {
    id: crate::compute_join_links::APPROVE_CARD,
    area: Area::Compute,
    params: APPROVE_PARAMS,
    floor: Floor::Owner,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "This server's compute machines",
        what_changes: "Approve {nodes} as this server's compute nodes",
        consequences: concat!(
            "Approving lets {nodes} take this server's compute jobs. What each machine says about itself (its name, system, ",
            "CPUs, memory) is its own word until it attaches. Agents with compute on get the new machines as they get every new node. ",
            "To take one off later: ",
            cli_name!(),
            " compute node remove <node>."
        ),
        scope: "{nodes}, for every workspace on this server",
        duration: "until the owner removes them",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "compute", path: concat!(cli_name!(), " compute node approve <node>… (the owner, in a terminal outside the agent)") },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: APPROVE_ROUTE,
        method: WallMethod::Post,
        params: &[("nodes", ParamFrom::Response("/error/nodes"))],
    }],
    coverage: WallCoverage::PrefixOnly,
    form: None,
    machine_hints: &[],
};

/// Never under "Allow all": the create card hands its approver a secret.
pub(crate) fn never_batched(action: &str) -> bool {
    action == JOIN_LINK_CREATE.id
}

/// The card that shows its approver the line (`forYou`).
pub(crate) fn is_reveal(action: &str) -> bool {
    action == JOIN_LINK_CREATE.id
}

fn list(ctx: &Ctx, key: &str) -> Vec<String> {
    match ctx.params.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) => s.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        _ => Vec::new(),
    }
}

/// At the ask: pin the asked machines' ids beside their names.
pub(crate) fn pin(action: &str, values: &mut Map<String, Value>) {
    if action != JOIN_APPROVE.id || !super::compute::compute_on() {
        return;
    }
    let names: Vec<String> = match values.get("nodes") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        Some(Value::String(s)) => s.split(',').map(|s| s.trim().to_string()).collect(),
        _ => return,
    };
    let ids: Vec<String> = {
        let h = k2_core::db::shared();
        let conn = h.lock();
        names.iter().filter_map(|n| store::find_node(&conn, n.trim())).filter(|n| n.state == "pending").map(|n| n.id).collect()
    };
    values.insert(PINNED_IDS.into(), json!(ids));
}

/// The new link as asked (the card never makes a pre-approved one).
fn asked_link(ctx: &Ctx) -> Result<Value, String> {
    let mut body = Map::new();
    if let Some(u) = text_param(ctx, "uses") {
        let n: u64 = u.parse().map_err(|_| format!("uses is a number from 1 to {}", jl::MAX_USES))?;
        body.insert("uses".into(), json!(n));
    }
    for k in ["expires", "label", "os"] {
        if let Some(v) = text_param(ctx, k) {
            body.insert(k.into(), json!(v));
        }
    }
    Ok(Value::Object(body))
}

fn check_create(ctx: &Ctx) -> Check {
    if !super::compute::compute_on() {
        return Check::Moved("compute nodes are off on this server".into());
    }
    if let Err(why) = asked_link(ctx) {
        return Check::Moved(why);
    }
    Check::Needed
}

fn apply_create(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if !super::compute::compute_on() {
        return Applied::Refused { code: "compute_off".into(), message: "compute nodes are off on this server".into() };
    }
    // The answer path checked this before deciding; again here, so no
    // other caller reaches the line without a screen.
    if !super::super::answer::current_answer().reveal {
        return Applied::Refused { code: super::password_reset::REVEAL_NEEDS_SCREEN.into(), message: REVEAL_HINT.into() };
    }
    let body = match asked_link(ctx) {
        Ok(b) => b,
        Err(m) => return Applied::Refused { code: "bad_request".into(), message: m },
    };
    if let Err(r) = super::switches::route_floor(who, CREATE_ROUTE) {
        return super::switches::applied(&r, "");
    }
    let asked_by = format!("agent:{}", ctx.workspace_handle);
    match crate::compute_join_links::create_card(&who_of(who), body.to_string().as_bytes(), &asked_by) {
        Ok(v) => {
            super::super::answer::set_for_answerer(json!({
                "kind": JOIN_LINK_CREATE.id,
                "line": v["line"],
                "code": v["code"],
                "uses": v["link"]["uses"],
                "expiresAt": v["link"]["expiresAt"],
                "label": v["link"]["label"],
                "revealSecs": REVEAL_SECS,
            }));
            let uses = v["link"]["uses"].as_u64().unwrap_or(0);
            Applied::Done {
                message: format!(
                    "A join link was made ({}, {uses} use{}, ends {}). The person who allowed it has the line; ask them for it on a secret card ({} thread secret). Machines that join wait for the owner's approval.",
                    v["link"]["id"].as_str().unwrap_or("?"),
                    if uses == 1 { "" } else { "s" },
                    v["link"]["expiresAt"].as_i64().map(jl::fmt_day).unwrap_or_default(),
                    k2_core::brand::CLI_NAME
                ),
            }
        }
        Err(r) => Applied::Refused { code: r.code.to_string(), message: r.hint },
    }
}

pub(crate) const REVEAL_HINT: &str = "approve this on a screen that can show the join line (the desktop app or the web), not the phone or a terminal answer";

fn pinned(ctx: &Ctx) -> Vec<String> {
    list(ctx, PINNED_IDS)
}

fn check_approve(ctx: &Ctx) -> Check {
    if !super::compute::compute_on() {
        return Check::Moved("compute nodes are off on this server".into());
    }
    let ids = pinned(ctx);
    if ids.is_empty() {
        return Check::Moved(format!("none of {} is waiting for approval", list(ctx, "nodes").join(", ")));
    }
    let h = k2_core::db::shared();
    let conn = h.lock();
    let waiting = ids.iter().filter_map(|id| store::node_by_id(&conn, id)).filter(|n| crate::compute_join_links::not_approvable(n).is_none()).count();
    if waiting == 0 {
        return Check::Moved("every asked machine was approved or removed already".into());
    }
    Check::Needed
}

fn apply_approve(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if !super::compute::compute_on() {
        return Applied::Refused { code: "compute_off".into(), message: "compute nodes are off on this server".into() };
    }
    if let Err(r) = super::switches::route_floor(who, APPROVE_ROUTE) {
        return super::switches::applied(&r, "");
    }
    let asked_by = format!("agent:{}", ctx.workspace_handle);
    match crate::compute_join_links::approve_card(&who_of(who), &pinned(ctx), &asked_by) {
        Ok(v) => {
            let approved: Vec<String> = v["approved"].as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let skipped: Vec<String> = v["skipped"]
                .as_array()
                .map(|a| a.iter().map(|s| format!("{} ({})", s["node"].as_str().unwrap_or("?"), s["why"].as_str().unwrap_or(""))).collect())
                .unwrap_or_default();
            if approved.is_empty() {
                return Applied::Refused { code: "stale".into(), message: format!("nothing approved: {}", skipped.join("; ")) };
            }
            let mut m = format!("Approved {}: they take this server's compute jobs now.", approved.join(", "));
            if !skipped.is_empty() {
                m.push_str(&format!(" Skipped: {}.", skipped.join("; ")));
            }
            Applied::Done { message: m }
        }
        Err(r) => Applied::Refused { code: r.code.to_string(), message: r.hint },
    }
}

/// The card's values beyond the words: for approve, each machine with
/// what it says about itself (unverified) and what the server saw; for
/// create, the link as it will be made. Shown, not hashed.
pub(crate) fn card_values(action: &str, ctx: &Ctx) -> Vec<k2_core::permission::card::KeyValue> {
    use k2_core::permission::card::KeyValue;
    if action == JOIN_LINK_CREATE.id {
        let n = asked_link(ctx).ok().unwrap_or_default();
        let uses = n["uses"].as_u64().unwrap_or(jl::DEFAULT_USES as u64);
        let expires = n["expires"].as_str().unwrap_or("7d").to_string();
        let mut out = vec![
            KeyValue { key: "uses".into(), value: uses.to_string() },
            KeyValue { key: "expires after".into(), value: expires },
            KeyValue { key: "approval".into(), value: "each machine waits for yours".into() },
        ];
        if let Some(l) = n["label"].as_str() {
            out.push(KeyValue { key: "label".into(), value: l.into() });
        }
        if let Some(o) = n["os"].as_str() {
            out.push(KeyValue { key: "machines".into(), value: format!("{o} only") });
        }
        return out;
    }
    if action != JOIN_APPROVE.id {
        return Vec::new();
    }
    let h = k2_core::db::shared();
    let conn = h.lock();
    pinned(ctx)
        .iter()
        .filter_map(|id| store::node_by_id(&conn, id))
        .map(|n| KeyValue { key: n.name.clone(), value: says_line(&conn, &n) })
        .collect()
}

/// `says: linux ubuntu 24.04 x86_64 · 16 CPUs · 64 GB · 800 GB free ·
/// joined 14:02 by 'ryzen pool' over the relay`.
pub(crate) fn says_line(conn: &rusqlite::Connection, n: &store::NodeRow) -> String {
    let Some(u) = jl::use_for_node(conn, &n.id) else {
        return "added with a one-time code (not approvable here)".into();
    };
    let f = &u.facts;
    let mut parts: Vec<String> = Vec::new();
    let sys = [f.get("os"), f.get("os_version"), f.get("arch")].into_iter().flatten().cloned().collect::<Vec<_>>().join(" ");
    if !sys.is_empty() {
        parts.push(sys);
    }
    if let Some(c) = f.get("cpus") {
        parts.push(format!("{c} CPUs"));
    }
    if let Some(m) = f.get("mem_mb").and_then(|m| m.parse::<u64>().ok()) {
        parts.push(format!("{} GB", (m + 512) / 1024));
    }
    if let Some(d) = f.get("disk_free_gb") {
        parts.push(format!("{d} GB free"));
    }
    if let Some(t) = f.get("tools_missing").filter(|t| !t.is_empty()) {
        parts.push(format!("missing {t}"));
    }
    let link = jl::get(conn, &u.link_id).and_then(|l| l.label).map(|l| format!("'{l}'")).unwrap_or_else(|| u.link_id.clone());
    let when = chrono::DateTime::<chrono::Utc>::from_timestamp(u.joined_at, 0).map(|d| d.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
    // The name the server made from the hostname, next to the hostname
    // (the owner can rename it on the card before Allow).
    let host = f.get("hostname").map(|h| h.trim()).filter(|h| !h.is_empty() && *h != n.name).map(|h| format!("from hostname {h} · ")).unwrap_or_default();
    format!("{host}says: {} (unverified) · joined {when} by {link} over {}", parts.join(" · "), u.route)
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &JOIN_LINK_CREATE, check: check_create, apply: apply_create },
        Registered { spec: &JOIN_APPROVE, check: check_approve, apply: apply_approve },
    ]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "compute_join_links_tests.rs"]
mod tests;
