//! `home-groups.add target= group= person=` (0.47.1, prd-hire-placement-v1):
//! an agent asks a person to put a workspace in one of that person's Home
//! groups. The agent does it itself only for an agent it hired, while "Let
//! this agent hire agents" is on (`crate::hire_placement`); anything else
//! `POST /cli/agents/home-groups/add` refuses its passport with
//! `home_group_needs_person`, naming the workspace, the group and the person
//! whose Home it is, which this action's wall teaches.
//!
//! **Whose card.** Home groups are a person's own (`homes_sync`), so the card
//! goes to the person whose Home it is and nobody else. In v1 an agent's
//! person is the server owner (`hire_placement::person_of`), so the floor is
//! [`Floor::GardenOwner`]: the owner person (the owner token, or a login the
//! owner linked), whatever their role; an admin who is another person never
//! sees it. `apply` checks it again by the Home itself: the Allow places only
//! into the answerer's own Home, and a card naming any other person's Home is
//! refused (`not_your_home`), so no answerer ever writes to someone else's
//! Home. (`--for <user>`, an agent asking for another person's Home, is a
//! follow-up: it needs a per-person floor.)
//!
//! One-time, click proof, no undo: the card makes exactly the placement it
//! names, once; taking the agent out again is the person's, on Home.

use k2_core::homes_sync::{self, GroupMiss};
use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind,
    ParamSpec, Proof, SettingsRef, Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use serde_json::{json, Value};

use super::held::{error_of, route_floor, text_param, who_of};
use super::switches::applied;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::hire_placement::{person_of, ADD_ACTION, HOME_GROUPS_ADD, NEEDS_PERSON};

/// The Allow came from someone whose Home the card doesn't name.
pub(crate) const NOT_YOUR_HOME: &str = "not_your_home";

const fn text(key: &'static str) -> ParamSpec {
    ParamSpec {
        key,
        kind: ParamKind::Text,
        required: true,
        list: false,
        choices: &[],
    }
}

pub(crate) static ADD_TO_HOME_GROUP: ActionSpec = ActionSpec {
    id: ADD_ACTION,
    area: Area::Misc,
    params: &[
        ParamSpec { key: "target", kind: ParamKind::Workspace, required: true, list: false, choices: &[] },
        text("group"),
        text("person"),
    ],
    floor: Floor::GardenOwner,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "{agentName} in your Home group {groupName}",
        what_changes: "Put {agentName} in your Home group {groupName}",
        consequences: "{agentName} shows under {groupName} on your Home, on every computer and phone you use. Only you can allow this: it is your Home. Nothing else about {agentName} changes, and {ws} gets no other say over your Home.",
        scope: "{agentName}",
        duration: "once",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "workspaces/{target}", path: "Home → right-click {agentName} → Move to group…" },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: NEEDS_PERSON },
        route_prefix: HOME_GROUPS_ADD,
        method: WallMethod::Post,
        params: &[
            ("target", ParamFrom::Response("/error/target")),
            ("group", ParamFrom::Response("/error/group")),
            ("person", ParamFrom::Response("/error/person")),
        ],
    }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

/// The card's values: the workspace, the group as asked, the person.
fn values(ctx: &Ctx) -> Result<(String, String, String), String> {
    let get = |key: &str, hint: &str| {
        text_param(ctx, key)
            .map(str::to_string)
            .ok_or_else(|| hint.to_string())
    };
    Ok((
        get("target", "name the workspace: target=<workspace>")?,
        get("group", "name the Home group: group=<name>")?,
        get("person", "name whose Home: person=<person>")?,
    ))
}

/// The names the person reads (Steward, 0.47.1): the agent by its display
/// name and the group by its name in that Home, never an id or a prefix as
/// the agent typed it (`{agentName}`, `{groupName}`; the values as asked
/// stay in the card's list). One that no longer resolves shows as asked.
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != ADD_ACTION {
        return None;
    }
    let mut out = ctx.clone();
    let target = text_param(ctx, "target").unwrap_or_default().to_string();
    let group = text_param(ctx, "group").unwrap_or_default().to_string();
    let agent = match crate::agent_harness::resolve(&target) {
        Ok(t) => {
            let name = k2_core::workspace::display::agent_display_name(&t.path);
            if name.trim().is_empty() {
                t.handle
            } else {
                name
            }
        }
        Err(_) => target,
    };
    let group_name = match text_param(ctx, "person") {
        Some(person) => {
            let db = k2_core::db::shared();
            let conn = db.lock();
            match homes_sync::tables_exist(&conn)
                .then(|| homes_sync::find_group(&conn, person, &group))
            {
                Some(Ok(Ok(g))) => g.name,
                _ => group,
            }
        }
        None => group,
    };
    out.params.insert("agentName".into(), json!(agent));
    out.params.insert("groupName".into(), json!(group_name));
    Some(out)
}

fn check_add(ctx: &Ctx) -> Check {
    let (target, group, person) = match values(ctx) {
        Ok(v) => v,
        Err(e) => return Check::Moved(e),
    };
    if let Err(r) = crate::agent_harness::resolve(&target) {
        let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        return Check::Moved(error_of(&v, "not_found").1);
    }
    let found = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if homes_sync::tables_exist(&conn) {
            homes_sync::find_group(&conn, &person, &group)
        } else {
            Ok(Err(GroupMiss::NoGroups))
        }
    };
    match found {
        Ok(Ok(_)) => Check::Needed,
        Ok(Err(GroupMiss::NoGroups)) => {
            Check::Moved("there are no Home groups for this Home yet".into())
        }
        Ok(Err(GroupMiss::NotFound)) => Check::Moved(format!("no Home group matches '{group}'")),
        Ok(Err(GroupMiss::Ambiguous(names))) => Check::Moved(format!(
            "'{group}' matches more than one Home group: {}",
            names.join(", ")
        )),
        Err(e) => Check::Moved(e.to_string()),
    }
}

fn apply_add(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    let (target, group, person) = match values(ctx) {
        Ok(v) => v,
        Err(e) => {
            return Applied::Refused {
                code: "bad_params".into(),
                message: e,
            }
        }
    };
    let caller = who_of(who);
    // The answerer's own Home, and only when it is the card's.
    let mine = match person_of(&caller) {
        Ok(p) => p,
        Err(r) => return applied(&r, ""),
    };
    if mine != person {
        return Applied::Refused {
            code: NOT_YOUR_HOME.into(),
            message: format!(
                "this card puts {target} in a Home group of another person's Home, not yours: only the person whose Home it is can allow it. Nothing was placed."
            ),
        };
    }
    if let Err(refused) = route_floor(HOME_GROUPS_ADD, who) {
        return refused;
    }
    let body = json!({ "group": group, "workspace": target }).to_string();
    let r = crate::hire_placement::handle(HOME_GROUPS_ADD, &caller, true, body.as_bytes());
    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    let name = v
        .pointer("/group/name")
        .and_then(Value::as_str)
        .unwrap_or(&group)
        .to_string();
    let message = if v["changed"] == Value::Bool(false) {
        format!("{target} was already in your Home group {name}.")
    } else {
        format!("{target} is in your Home group {name} now.")
    };
    applied(&r, message)
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered {
        spec: &ADD_TO_HOME_GROUP,
        check: check_add,
        apply: apply_add,
    }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "home_groups_tests.rs"]
mod tests;
