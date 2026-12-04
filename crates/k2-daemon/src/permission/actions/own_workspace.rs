//! An agent's own workspace (Rosson 2026-12-04): the few changes to it
//! that a person makes, each a card the agent raises.
//!
//! - `workspace.set-handle handle=`: its handle (other agents and servers
//!   reach it by it). Walls: `POST /cli/workspace/set-handle`
//!   (`handle_needs_person`) and `POST /cli/agent/identity` with a handle
//!   (`agent_cannot_rename`).
//! - `context.remove layer=` and `context.off layer=`: removing one of its
//!   context layers, or turning one off (`context_needs_person`).
//! - `wiki.serve`: starting its wiki's site, which publishes the notes
//!   (`wiki_serve_needs_person`).
//!
//! Audit 2c (a person's steps, each a card the agent raises for its own
//! workspace only; the routes refuse a passport with `owner_only`,
//! `own_workspace_routes::PERSON_ROUTES` and `hire_routes`):
//!
//! - `agent.retire`: retire itself (its folder is archived, never deleted).
//! - `workspace.remove`: take itself off this server's list (files stay).
//! - `wiki.location-approve`: approve where its linked wiki points (the
//!   owner's).
//! - `team.link team=` and `team.unlink link=`: link a hired team to it, or
//!   remove one of its team links.
//!
//! The agent's own routes refuse these with the code
//! ([`crate::own_workspace_routes::needs_person`]). The owner or an admin
//! taps Allow and `apply` runs the same handler for the asking workspace,
//! after the route's own floor with the answerer's role at the click.
//! One-time, click proof, no undo: each card makes exactly the change it
//! names, once.

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef,
    Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use serde_json::{json, Value};

use super::held::{route_floor, text_param};
use super::switches::applied;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::cli_response::CliResponse;
use crate::own_workspace_routes::{CONTEXT_NEEDS_PERSON, HANDLE_NEEDS_PERSON, WIKI_SERVE_NEEDS_PERSON};

pub(crate) const SET_HANDLE_ACTION: &str = "workspace.set-handle";
pub(crate) const CONTEXT_REMOVE_ACTION: &str = "context.remove";
pub(crate) const CONTEXT_OFF_ACTION: &str = "context.off";
pub(crate) const WIKI_SERVE_ACTION: &str = "wiki.serve";

pub(crate) const SET_HANDLE_ROUTE: &str = "/cli/workspace/set-handle";
pub(crate) const IDENTITY_ROUTE: &str = "/cli/agent/identity";
pub(crate) const CONTEXT_REMOVE_ROUTE: &str = "/cli/context/remove";
pub(crate) const CONTEXT_SET_ENABLED_ROUTE: &str = "/cli/context/set-enabled";
pub(crate) const WIKI_SERVE_ROUTE: &str = "/cli/wiki/serve";
pub(crate) const WIKI_SERVE_ON_ROUTE: &str = "/cli/wiki/serve/on";

pub(crate) const RETIRE_ACTION: &str = "agent.retire";
pub(crate) const REMOVE_ACTION: &str = "workspace.remove";
pub(crate) const WIKI_LOCATION_ACTION: &str = "wiki.location-approve";
pub(crate) const TEAM_LINK_ACTION: &str = "team.link";
pub(crate) const TEAM_UNLINK_ACTION: &str = "team.unlink";

pub(crate) const RETIRE_ROUTE: &str = "/cli/agent/retire";
pub(crate) const REMOVE_ROUTE: &str = "/cli/workspace/remove";
pub(crate) const WIKI_LOCATION_ROUTE: &str = "/cli/wiki/location/approve";
pub(crate) const TEAM_LINK_ROUTE: &str = "/cli/agent-teams/link";
pub(crate) const TEAM_UNLINK_ROUTE: &str = "/cli/agent-teams/unlink";

const SETTINGS: SettingsRef = SettingsRef { page: "workspaces/{ws}", path: "Settings → Workspaces / Agents → {ws}" };

const fn text(key: &'static str) -> ParamSpec {
    ParamSpec { key, kind: ParamKind::Text, required: true, list: false, choices: &[] }
}

const fn wall(code: &'static str, route: &'static str, params: &'static [(&'static str, ParamFrom)]) -> Wall {
    Wall { matches: WallMatch::Code { status: 403, code }, route_prefix: route, method: WallMethod::Post, params }
}

const fn one_time(id: &'static str, params: &'static [ParamSpec], words: Words, walls: &'static [Wall]) -> ActionSpec {
    one_time_in(Area::Misc, Floor::Admin, id, params, words, walls)
}

const fn one_time_in(area: Area, floor: Floor, id: &'static str, params: &'static [ParamSpec], words: Words, walls: &'static [Wall]) -> ActionSpec {
    ActionSpec {
        id,
        area,
        params,
        floor,
        direction: Direction::Loosen,
        grant: Grant::OneTime,
        proof: Proof::Click,
        expiry: Expiry::STANDARD,
        words,
        undo: Undo::None,
        settings: SETTINGS,
        walls,
        coverage: WallCoverage::Code,
        form: None,
        machine_hints: &[],
    }
}

pub(crate) static SET_HANDLE: ActionSpec = one_time(
    SET_HANDLE_ACTION,
    &[text("handle")],
    Words {
        setting: "{ws}'s handle",
        what_changes: "Change {ws}'s handle to {handle}",
        consequences: "Other agents and servers reach {ws} by its handle: their links to the old one break until they reconnect. The old handle stays with {ws} and is never given to another workspace.",
        scope: "{ws}",
        duration: "once",
        retry: "",
    },
    &[
        wall(HANDLE_NEEDS_PERSON, SET_HANDLE_ROUTE, &[("handle", ParamFrom::Response("/error/handle"))]),
        wall("agent_cannot_rename", IDENTITY_ROUTE, &[("handle", ParamFrom::Body("/handle"))]),
    ],
);

pub(crate) static CONTEXT_REMOVE: ActionSpec = one_time(
    CONTEXT_REMOVE_ACTION,
    &[text("layer")],
    Words {
        setting: "{ws}'s context layer {layer}",
        what_changes: "Remove the context layer {layer} from {ws}",
        consequences: "{ws}'s agent no longer starts with that layer. The file it pointed at stays where it is.",
        scope: "{ws}",
        duration: "once",
        retry: "",
    },
    &[wall(CONTEXT_NEEDS_PERSON, CONTEXT_REMOVE_ROUTE, &[("layer", ParamFrom::Response("/error/layer"))])],
);

pub(crate) static CONTEXT_OFF: ActionSpec = one_time(
    CONTEXT_OFF_ACTION,
    &[text("layer")],
    Words {
        setting: "{ws}'s context layer {layer}",
        what_changes: "Turn off the context layer {layer} in {ws}",
        consequences: "{ws}'s agent no longer starts with that layer until it is turned on again. The layer stays in the list.",
        scope: "{ws}",
        duration: "once",
        retry: "",
    },
    &[wall(CONTEXT_NEEDS_PERSON, CONTEXT_SET_ENABLED_ROUTE, &[("layer", ParamFrom::Response("/error/layer"))])],
);

pub(crate) static WIKI_SERVE: ActionSpec = one_time(
    WIKI_SERVE_ACTION,
    &[],
    Words {
        setting: "{ws}'s wiki site",
        what_changes: "Start {ws}'s wiki site",
        consequences: "{ws}'s wiki notes are served as a website on this computer. {ws}'s agent may stop it again on its own.",
        scope: "{ws}",
        duration: "once",
        retry: "",
    },
    &[wall(WIKI_SERVE_NEEDS_PERSON, WIKI_SERVE_ROUTE, &[])],
);

pub(crate) static RETIRE: ActionSpec = one_time(
    RETIRE_ACTION,
    &[],
    Words {
        setting: "{ws}",
        what_changes: "Retire {ws}",
        consequences: "Its sessions stop, its connections and team links are removed and its folder is archived, never deleted. Only the owner brings it back.",
        scope: "{ws}",
        duration: "once",
        retry: "",
    },
    &[wall("owner_only", RETIRE_ROUTE, &[])],
);

pub(crate) static REMOVE: ActionSpec = one_time(
    REMOVE_ACTION,
    &[],
    Words {
        setting: "{ws} on this server's list",
        what_changes: "Remove {ws} from this server's workspaces",
        consequences: "{ws} leaves the list and its sessions stop. Its folder and files stay where they are; adding the folder again brings it back.",
        scope: "{ws}",
        duration: "once",
        retry: "",
    },
    &[wall("owner_only", REMOVE_ROUTE, &[])],
);

pub(crate) static WIKI_LOCATION: ActionSpec = one_time_in(
    Area::Misc,
    Floor::Owner,
    WIKI_LOCATION_ACTION,
    &[],
    Words {
        setting: "{ws}'s wiki location",
        what_changes: "Approve where {ws}'s wiki points now as its wiki location",
        consequences: "API keys and templates may add notes to {ws}'s wiki there. If the link moves, it needs approving again.",
        scope: "{ws}",
        duration: "until the wiki's link moves",
        retry: "",
    },
    &[wall("owner_only", WIKI_LOCATION_ROUTE, &[])],
);

pub(crate) static TEAM_LINK: ActionSpec = one_time_in(
    Area::Teams,
    Floor::Admin,
    TEAM_LINK_ACTION,
    &[text("team")],
    Words {
        setting: "{ws}'s team links",
        what_changes: "Link the team {team} to {ws}",
        consequences: "{ws} and the team's lead can message each other and the team works for {ws}.",
        scope: "{ws}",
        duration: "until someone unlinks it",
        retry: "",
    },
    &[wall("owner_only", TEAM_LINK_ROUTE, &[("team", ParamFrom::Body("/team"))])],
);

pub(crate) static TEAM_UNLINK: ActionSpec = one_time_in(
    Area::Teams,
    Floor::Admin,
    TEAM_UNLINK_ACTION,
    &[text("link")],
    Words {
        setting: "{ws}'s team links",
        what_changes: "Remove {ws}'s team link {link}",
        consequences: "{ws} and that team stop working together through the link. The team itself stays hired.",
        scope: "{ws}",
        duration: "once",
        retry: "",
    },
    &[wall("owner_only", TEAM_UNLINK_ROUTE, &[("link", ParamFrom::Body("/link"))])],
);

/// The asking workspace's folder (the request's own, from its passport).
fn folder(ctx: &Ctx) -> Result<String, String> {
    crate::workspace_msg::resolve_workspace(&ctx.workspace_id).ok_or_else(|| format!("the workspace {} is gone", ctx.workspace_handle))
}

fn need(ctx: &Ctx, key: &str, hint: &str) -> Result<String, String> {
    text_param(ctx, key).map(str::to_string).ok_or_else(|| hint.to_string())
}

fn bad(e: String) -> Applied {
    Applied::Refused { code: "bad_params".into(), message: e }
}

fn check_set_handle(ctx: &Ctx) -> Check {
    match need(ctx, "handle", "name the handle: handle=<handle>") {
        Err(e) => Check::Moved(e),
        Ok(h) if h.eq_ignore_ascii_case(&ctx.workspace_handle) => Check::AlreadyDone,
        Ok(_) => Check::Needed,
    }
}

/// The layer named, on the asking workspace: still there.
fn layer_check(ctx: &Ctx) -> Check {
    let (path, layer) = match (folder(ctx), need(ctx, "layer", "name the layer: layer=<id>")) {
        (Ok(p), Ok(l)) => (p, l),
        (Err(e), _) | (_, Err(e)) => return Check::Moved(e),
    };
    match k2_core::workspace::context_layers::list_layers(&path) {
        Ok(layers) if layers.iter().any(|l| l.id == layer) => Check::Needed,
        Ok(_) => Check::Moved(format!("{} has no context layer {layer}", ctx.workspace_handle)),
        Err(e) => Check::Moved(e.to_string()),
    }
}

fn apply_set_handle(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let (path, handle) = match (folder(ctx), need(ctx, "handle", "name the handle: handle=<handle>")) {
        (Ok(p), Ok(h)) => (p, h),
        (Err(e), _) | (_, Err(e)) => return bad(e),
    };
    if let Err(refused) = route_floor(SET_HANDLE_ROUTE, who) {
        return refused;
    }
    let r = crate::workspace_routes::handle_set_handle(json!({ "project": path, "handle": handle }).to_string().as_bytes());
    let now = serde_json::from_str::<Value>(&r.body).ok().and_then(|v| v.get("handle").and_then(Value::as_str).map(str::to_string));
    applied(&r, format!("{}'s handle is {} now.", ctx.workspace_handle, now.unwrap_or(handle)))
}

fn apply_context(who: &Answerer, route: &str, body: Value, done: String) -> Applied {
    if let Err(refused) = route_floor(route, who) {
        return refused;
    }
    applied(&crate::context_routes::dispatch_post(route, body.to_string().as_bytes()), done)
}

fn apply_context_remove(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let (path, layer) = match (folder(ctx), need(ctx, "layer", "name the layer: layer=<id>")) {
        (Ok(p), Ok(l)) => (p, l),
        (Err(e), _) | (_, Err(e)) => return bad(e),
    };
    let done = format!("The context layer {layer} is removed from {}.", ctx.workspace_handle);
    apply_context(who, CONTEXT_REMOVE_ROUTE, json!({ "project": path, "id": layer }), done)
}

fn apply_context_off(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let (path, layer) = match (folder(ctx), need(ctx, "layer", "name the layer: layer=<id>")) {
        (Ok(p), Ok(l)) => (p, l),
        (Err(e), _) | (_, Err(e)) => return bad(e),
    };
    let done = format!("The context layer {layer} is off in {}.", ctx.workspace_handle);
    apply_context(who, CONTEXT_SET_ENABLED_ROUTE, json!({ "project": path, "id": layer, "enabled": false }), done)
}

fn apply_wiki_serve(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let path = match folder(ctx) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    if let Err(refused) = route_floor(WIKI_SERVE_ON_ROUTE, who) {
        return refused;
    }
    let params = std::collections::HashMap::from([("project".to_string(), path)]);
    let r = crate::wiki_routes::dispatch_post(WIKI_SERVE_ON_ROUTE, &params);
    applied(&r, format!("{}'s wiki site is running.", ctx.workspace_handle))
}

fn check_folder(ctx: &Ctx) -> Check {
    match folder(ctx) {
        Ok(_) => Check::Needed,
        Err(e) => Check::Moved(e),
    }
}

fn check_wiki_location(ctx: &Ctx) -> Check {
    let path = match folder(ctx) {
        Ok(p) => p,
        Err(e) => return Check::Moved(e),
    };
    match k2_core::wiki::location::state(std::path::Path::new(&path)) {
        Ok(st) if st.status == "approved" => Check::AlreadyDone,
        Ok(st) if st.status == "not_approved" || st.status == "changed" => Check::Needed,
        Ok(st) => Check::Moved(st.line()),
        Err(e) => Check::Moved(e),
    }
}

/// The link `link=` names, when it is one of the asking workspace's.
fn own_link(ctx: &Ctx) -> Result<k2_core::hire::links::Link, String> {
    let id = need(ctx, "link", "name the link: link=<lnk_…>")?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    match k2_core::hire::links::get(&conn, &id) {
        Some(l) if l.consumer_workspace_id == ctx.workspace_id || l.team_lead_workspace_id == ctx.workspace_id => Ok(l),
        Some(_) => Err(format!("the link {id} isn't one of {}'s", ctx.workspace_handle)),
        None => Err(format!("no link {id}")),
    }
}

fn check_team_link(ctx: &Ctx) -> Check {
    match (folder(ctx), need(ctx, "team", "name the team: team=<instance id | workspace>")) {
        (Ok(_), Ok(_)) => Check::Needed,
        (Err(e), _) | (_, Err(e)) => Check::Moved(e),
    }
}

fn check_team_unlink(ctx: &Ctx) -> Check {
    match own_link(ctx) {
        Ok(_) => Check::Needed,
        Err(e) => Check::Moved(e),
    }
}

fn apply_retire(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let path = match folder(ctx) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    if let Err(refused) = route_floor(RETIRE_ROUTE, who) {
        return refused;
    }
    let r = crate::agent_retire::handle_agent_retire(json!({ "q": path }).to_string().as_bytes());
    applied(&r, format!("{} is retired; its folder is archived.", ctx.workspace_handle))
}

fn apply_remove(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let path = match folder(ctx) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    if let Err(refused) = route_floor(REMOVE_ROUTE, who) {
        return refused;
    }
    let params = std::collections::HashMap::from([("path".to_string(), path)]);
    let r = crate::workspace_routes::dispatch(REMOVE_ROUTE, &params).unwrap_or_else(CliResponse::not_found);
    applied(&r, format!("{} is off this server's list; its files stay.", ctx.workspace_handle))
}

fn apply_wiki_location(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let path = match folder(ctx) {
        Ok(p) => p,
        Err(e) => return bad(e),
    };
    if let Err(refused) = route_floor(WIKI_LOCATION_ROUTE, who) {
        return refused;
    }
    let params = std::collections::HashMap::from([("project".to_string(), path)]);
    let r = crate::wiki_routes::handle_location_approve(&params);
    applied(&r, format!("{}'s wiki location is approved.", ctx.workspace_handle))
}

fn apply_team_link(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let (path, team) = match (folder(ctx), need(ctx, "team", "name the team: team=<instance id | workspace>")) {
        (Ok(p), Ok(t)) => (p, t),
        (Err(e), _) | (_, Err(e)) => return bad(e),
    };
    if let Err(refused) = route_floor(TEAM_LINK_ROUTE, who) {
        return refused;
    }
    let r = crate::hire_routes::link_as(who, json!({ "team": team, "workspace": path }).to_string().as_bytes());
    applied(&r, format!("The team {team} is linked to {}.", ctx.workspace_handle))
}

fn apply_team_unlink(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let link = match own_link(ctx) {
        Ok(l) => l,
        Err(e) => return bad(e),
    };
    if let Err(refused) = route_floor(TEAM_UNLINK_ROUTE, who) {
        return refused;
    }
    let r = crate::hire_routes::unlink_as(who, json!({ "link": link.id }).to_string().as_bytes());
    applied(&r, format!("{}'s team link {} is removed.", ctx.workspace_handle, link.id))
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &SET_HANDLE, check: check_set_handle, apply: apply_set_handle },
        Registered { spec: &CONTEXT_REMOVE, check: layer_check, apply: apply_context_remove },
        Registered { spec: &CONTEXT_OFF, check: layer_check, apply: apply_context_off },
        Registered { spec: &WIKI_SERVE, check: check_folder, apply: apply_wiki_serve },
        Registered { spec: &RETIRE, check: check_folder, apply: apply_retire },
        Registered { spec: &REMOVE, check: check_folder, apply: apply_remove },
        Registered { spec: &WIKI_LOCATION, check: check_wiki_location, apply: apply_wiki_location },
        Registered { spec: &TEAM_LINK, check: check_team_link, apply: apply_team_link },
        Registered { spec: &TEAM_UNLINK, check: check_team_unlink, apply: apply_team_unlink },
    ]
}

/// Retiring or removing itself, and its handle: each read and answered on
/// its own, never under "Allow all".
pub(crate) fn never_batched(id: &str) -> bool {
    matches!(id, RETIRE_ACTION | REMOVE_ACTION | SET_HANDLE_ACTION)
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "own_workspace_tests.rs"]
mod tests;
