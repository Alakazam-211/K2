//! `resources.add-other target= path=`, `resources.remove-other target=
//! path=` and `resources.list-other target=` (0.47.0, Rosson 2026-12-04):
//! an agent asks a person to pin, unpin or list a file in ANOTHER
//! workspace's resources (the Files drawer). The agent manages its own
//! workspace's resources itself; naming another workspace is refused at
//! the route with `own_workspace_only`, which names the workspace, the op
//! and the file, and these cards' walls teach it.
//!
//! - **Who answers:** an Admin (the owner token, an Owner or an Admin
//!   login). Proof: a click. Admin tier (prd-permission-card-tiers-v1
//!   §2.3): asked only while the agent's own admin cards are on.
//! - **Once, always.** Allow runs exactly that request, once, through the
//!   route's own handler ([`crate::workspace_resources_routes::run_for_person`])
//!   as the person who clicked: the fence (inside that workspace, no `..`,
//!   no symlink out) runs again at the click.
//! - **Stale:** the workspace is gone or is the asker's own (run it
//!   yourself). `already_done`: the file is already pinned (add) or not
//!   pinned (remove).

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef,
    Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use serde_json::Value;

use super::held::{error_of, route_floor, text_param};
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::workspace_resources_routes::{ADD, LIST, OWN_WORKSPACE_ONLY, REMOVE};
use k2_core::brand::CLI_NAME;

pub const ADD_ACTION: &str = "resources.add-other";
pub const REMOVE_ACTION: &str = "resources.remove-other";
pub const LIST_ACTION: &str = "resources.list-other";

/// The most files a list card's answer names.
const LIST_SHOWN: usize = 50;

const FILE_PARAMS: &[ParamSpec] = &[
    ParamSpec { key: "target", kind: ParamKind::Workspace, required: true, list: false, choices: &[] },
    ParamSpec { key: "path", kind: ParamKind::Path, required: true, list: false, choices: &[] },
];
const LIST_PARAMS: &[ParamSpec] = &[ParamSpec { key: "target", kind: ParamKind::Workspace, required: true, list: false, choices: &[] }];

/// The refusal names the workspace and the file.
const FILE_WALL_PARAMS: &[(&str, ParamFrom)] =
    &[("target", ParamFrom::Response("/error/workspace")), ("path", ParamFrom::Response("/error/path"))];
const LIST_WALL_PARAMS: &[(&str, ParamFrom)] = &[("target", ParamFrom::Response("/error/workspace"))];

const SETTINGS: SettingsRef = SettingsRef { page: "workspaces/{target}", path: "{target}'s Files drawer → Resources" };

const fn wall(route: &'static str, method: WallMethod, params: &'static [(&'static str, ParamFrom)]) -> Wall {
    Wall { matches: WallMatch::Code { status: 403, code: OWN_WORKSPACE_ONLY }, route_prefix: route, method, params }
}

pub(crate) static ADD_OTHER: ActionSpec = ActionSpec {
    id: ADD_ACTION,
    area: Area::Misc,
    params: FILE_PARAMS,
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "{target}'s resources",
        what_changes: "Pin {path} in {target}'s resources",
        consequences: "{path} shows in {target}'s Files drawer and in its agent's resources, as if {target} pinned it. The file must be inside {target}'s folder. Nothing else in {target} changes, and {ws} gets no other access to it.",
        scope: "{path} in {target}",
        duration: "once",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[wall(ADD, WallMethod::Post, FILE_WALL_PARAMS)],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

pub(crate) static REMOVE_OTHER: ActionSpec = ActionSpec {
    id: REMOVE_ACTION,
    area: Area::Misc,
    params: FILE_PARAMS,
    floor: Floor::Admin,
    direction: Direction::Tighten,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "{target}'s resources",
        what_changes: "Unpin {path} from {target}'s resources",
        consequences: "{path} no longer shows in {target}'s Files drawer or its agent's resources. The file itself isn't touched. Nothing else in {target} changes, and {ws} gets no other access to it.",
        scope: "{path} in {target}",
        duration: "once",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[wall(REMOVE, WallMethod::Post, FILE_WALL_PARAMS)],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

pub(crate) static LIST_OTHER: ActionSpec = ActionSpec {
    id: LIST_ACTION,
    area: Area::Misc,
    params: LIST_PARAMS,
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "{target}'s resources",
        what_changes: "Show {ws} the list of files pinned in {target}'s resources",
        consequences: "{ws} gets the names and paths of the files pinned in {target}'s Files drawer, once, as they are now. It can't open them or see later changes, and nothing in {target} changes.",
        scope: "{target}'s resources list",
        duration: "once",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[wall(LIST, WallMethod::Get, LIST_WALL_PARAMS)],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

/// The named workspace: on this server, and not the asker's own.
fn target_of(ctx: &Ctx) -> Result<crate::sidecar_routes::Workspace, String> {
    let token = text_param(ctx, "target").ok_or("name the workspace: target=<workspace>")?;
    let target = crate::sidecar_routes::workspace_by_token(token).ok_or_else(|| format!("workspace not found: {token}"))?;
    if target.id == ctx.workspace_id {
        return Err(format!(
            "{} is your own workspace: run {CLI_NAME} workspace resources yourself (leave out --workspace), no card needed",
            target.handle
        ));
    }
    Ok(target)
}

fn file_of(ctx: &Ctx) -> Result<&str, String> {
    text_param(ctx, "path").ok_or_else(|| "name the file: path=<absolute path inside that workspace>".to_string())
}

fn check_add(ctx: &Ctx) -> Check {
    let (target, file) = match target_of(ctx).and_then(|t| file_of(ctx).map(|f| (t, f))) {
        Ok(v) => v,
        Err(e) => return Check::Moved(e),
    };
    match crate::workspace_resources_routes::is_pinned(&target.id, file) {
        Ok(true) => Check::AlreadyDone,
        Ok(false) => Check::Needed,
        Err(e) => Check::Moved(e),
    }
}

fn check_remove(ctx: &Ctx) -> Check {
    let (target, file) = match target_of(ctx).and_then(|t| file_of(ctx).map(|f| (t, f))) {
        Ok(v) => v,
        Err(e) => return Check::Moved(e),
    };
    match crate::workspace_resources_routes::is_pinned(&target.id, file) {
        Ok(true) => Check::Needed,
        Ok(false) => Check::AlreadyDone,
        Err(e) => Check::Moved(e),
    }
}

fn check_list(ctx: &Ctx) -> Check {
    match target_of(ctx) {
        Ok(_) => Check::Needed,
        Err(e) => Check::Moved(e),
    }
}

/// The list route's own GET floor (`route_floor` reads POST rows): the
/// owner token passes; a login below it, or no GET row, refuses.
fn get_floor(who: &Answerer) -> Result<(), Applied> {
    let Answerer::Login { role, .. } = who else { return Ok(()) };
    let role = k2_core::connect_users::Role::parse_wire(role).unwrap_or(k2_core::connect_users::Role::Member);
    let Some(floor) = crate::routes::route_policy::lookup(LIST).and_then(|r| r.get) else {
        return Err(Applied::Refused { code: "route_unclassified".into(), message: format!("{LIST} has no GET row in the route policy") });
    };
    if floor.admits(role) {
        Ok(())
    } else {
        Err(Applied::Refused {
            code: "role_required".into(),
            message: format!("this needs an {} login on this server; you are signed in as {}", floor.as_wire(), role.as_wire()),
        })
    }
}

/// The route's own handler for `target`, as the person who clicked (the
/// route's floor checked for a login first).
fn run(ctx: &Ctx, who: &Answerer, route: &str, file: Option<&str>) -> Result<(crate::sidecar_routes::Workspace, Value), Applied> {
    let target = target_of(ctx).map_err(|e| Applied::Refused { code: "bad_params".into(), message: e })?;
    if route == LIST { get_floor(who)? } else { route_floor(route, who)? };
    let r = crate::workspace_resources_routes::run_for_person(route, &target.id, file);
    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    if !r.status.starts_with("200") {
        let (code, message) = error_of(&v, "resources_refused");
        return Err(Applied::Refused { code, message });
    }
    Ok((target, v))
}

fn apply_add(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let file = match file_of(ctx) {
        Ok(f) => f,
        Err(e) => return Applied::Refused { code: "bad_params".into(), message: e },
    };
    match run(ctx, who, ADD, Some(file)) {
        Ok((t, v)) => Applied::Done { message: format!("{} is pinned in {}'s resources.", v["filePath"].as_str().unwrap_or(file), t.handle) },
        Err(refused) => refused,
    }
}

fn apply_remove(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let file = match file_of(ctx) {
        Ok(f) => f,
        Err(e) => return Applied::Refused { code: "bad_params".into(), message: e },
    };
    match run(ctx, who, REMOVE, Some(file)) {
        Ok((t, _)) => Applied::Done { message: format!("{file} is unpinned from {}'s resources.", t.handle) },
        Err(refused) => refused,
    }
}

fn apply_list(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    match run(ctx, who, LIST, None) {
        Ok((t, v)) => {
            let files: Vec<&str> = v["docs"].as_array().map(|a| a.iter().filter_map(|d| d["filePath"].as_str()).collect()).unwrap_or_default();
            if files.is_empty() {
                return Applied::Done { message: format!("{} has no pinned resources.", t.handle) };
            }
            let shown: Vec<&str> = files.iter().take(LIST_SHOWN).copied().collect();
            let more = files.len().saturating_sub(LIST_SHOWN);
            let tail = if more > 0 { format!(" (and {more} more)") } else { String::new() };
            Applied::Done { message: format!("{}'s resources ({}): {}{tail}", t.handle, files.len(), shown.join(", ")) }
        }
        Err(refused) => refused,
    }
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![
        Registered { spec: &ADD_OTHER, check: check_add, apply: apply_add },
        Registered { spec: &REMOVE_OTHER, check: check_remove, apply: apply_remove },
        Registered { spec: &LIST_OTHER, check: check_list, apply: apply_list },
    ]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "workspace_resources_tests.rs"]
mod tests;
