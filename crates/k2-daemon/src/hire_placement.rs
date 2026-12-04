//! What "Let this agent hire agents" covers after the hire itself (0.47.1,
//! `.k2/prds/prd-hire-placement-v1.md`): placing an agent it hired. While
//! the switch is on, an agent may, with no card, for a workspace the hire
//! record says it hired (`ledger::hired_by_agent`: `k2 agent hire` from its
//! own session, the member still live):
//!
//! - put it in an existing focus group (`POST /cli/focus-groups/assign`,
//!   [`focus_assign`]; making a group stays a person's step, and so does
//!   taking it out of every group);
//! - put it in one of its person's Home groups (`/cli/agents/home-groups`,
//!   this module's routes; making a Home group stays the person's);
//! - connect it (`POST /cli/connections action=add project=<it>`,
//!   [`connections_source`]) to itself, or to anyone when the hirer may add
//!   connections itself ("Let this agent add connections").
//!
//! Anything else stays as before: a person's step, or a permission card.
//! Every placement made this way is a `hire_events` row on the hire's own
//! record (the owner sees it in `k2 agent instances --instance <id>`) and
//! one `auth-audit.jsonl` line, as the hire's other steps are.
//!
//! **Whose Home.** Home groups belong to a person (`homes_sync`): the owner
//! token and a login place into their own groups; an agent places into the
//! server owner's groups (the person an agent on this server works for).
//!
//! ```text
//! GET  /cli/agents/home-groups       {ok, person, groups[{id, name}], focusGroupsOn}
//! POST /cli/agents/home-groups/add   {workspace?, group, dryRun?}
//!                                    → {ok, changed, dryRun?, group{id, name}, workspace?}
//! ```

use serde_json::{json, Value};

use k2_core::hire::{ledger, HireCaller};
use k2_core::homes_sync::{self, GroupMiss, Placement};
use k2_core::{cli_name, product_name};

use crate::cli_response::CliResponse;
use crate::compute_routes::Who;
use crate::session_events::SessionEvent;

/// `GET`: the caller's person's Home groups, and whether focus groups are on.
pub const HOME_GROUPS: &str = "/cli/agents/home-groups";
/// `POST`: put a workspace in one of them.
pub const HOME_GROUPS_ADD: &str = "/cli/agents/home-groups/add";
pub const PATHS: &[&str] = &[HOME_GROUPS, HOME_GROUPS_ADD];

/// An agent asked to place a workspace it didn't hire (or its hire switch
/// is off): a person does it on Home.
pub const NEEDS_PERSON: &str = "home_group_needs_person";
/// The person has no Home groups on this server yet.
pub const NO_GROUPS: &str = "no_home_groups";
/// The permission card a person answers for an agent's placement it may not
/// make itself (`permission::actions::home_groups`).
pub const ADD_ACTION: &str = "home-groups.add";

/// The hire-record actions placements are recorded under.
pub const EVENT_FOCUS: &str = "hire-place-focus-group";
pub const EVENT_HOME: &str = "hire-place-home-group";
pub const EVENT_CONNECT: &str = "hire-connect";

/// The live hire instance by which the agent of `hirer` hired `target`,
/// while that agent's "Let this agent hire agents" is on. `None` for
/// anything else: its own workspace, a workspace it didn't hire (the owner,
/// a login, a key, or a person in its shell tab hired it), a retired
/// member, the switch off.
pub(crate) fn own_hire(hirer: &str, target: &str) -> Option<String> {
    let (hirer, target) = (hirer.trim(), target.trim());
    if hirer.is_empty() || target.is_empty() || hirer == target {
        return None;
    }
    if !k2_core::workspace::settings::agents_can_hire_agents(hirer) {
        return None;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    if !ledger::hired_by_agent(&conn, hirer, target) {
        return None;
    }
    ledger::instance_of_workspace(&conn, target)
}

/// One placement on the hire's record (`hire_events`, read with the
/// instance) and one audit line.
pub(crate) fn record(hirer: &str, instance: &str, action: &str, what: &str) {
    let caller = HireCaller::Agent {
        workspace_id: hirer.to_string(),
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        ledger::event(
            &conn,
            action,
            &caller,
            Some(instance),
            None,
            None,
            "ok",
            Some(what),
            None,
        );
    }
    crate::hire_routes::audit(action, &caller.actor(), &format!("ok {instance} {what}"));
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `POST /cli/focus-groups/assign` from an agent's passport: the answer
/// when the hire covers it (into an existing group, for a workspace it
/// hired, switch on), else `None` and the route refuses as before
/// (`focus_group_needs_person`, the card).
pub(crate) fn focus_assign(agent_ws: &str, body: &[u8]) -> Option<CliResponse> {
    let req: Value = serde_json::from_slice(body).ok()?;
    let target = text(&req, "projectId")?;
    // Out of every group is not a placement: a person's, as before.
    let group_id = text(&req, "focusGroupId")?;
    let group = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::FocusGroup::get(&conn, &group_id).ok()?
    };
    let instance = own_hire(agent_ws, &target)?;
    let r = crate::db_routes::dispatch_unit4_post(crate::focus_group_routes::ASSIGN, body);
    if r.status.starts_with('2') {
        record(
            agent_ws,
            &instance,
            EVENT_FOCUS,
            &format!(
                "{} in focus group '{}'",
                crate::focus_group_routes::workspace_handle(&target),
                group.name
            ),
        );
    }
    Some(r)
}

/// Where an agent's `connections add|remove` acts. The passport stamps the
/// request's `project` with the caller's own workspace; the request's own
/// claim is kept beside it (`caller_workspace::CLIENT_PROJECT_KEY`).
///
/// - No claim, the caller's own workspace, or a folder that is no
///   registered workspace: the caller's own (`Ok(None)`), as before.
/// - A workspace it hired, for an `add` its hire covers: `Ok(Some((path,
///   instance)))`, and the add is made there (0.47.1: before this, it was
///   made from the caller's own workspace and answered `noop`, so
///   `k2 agent hire --connect` reported "edge exists" and connected nothing).
/// - Any other workspace: refused (403 `connections_other_workspace`),
///   never silently the caller's own.
pub(crate) fn connections_source(
    params: &std::collections::HashMap<String, String>,
    action: &str,
    target: Option<&str>,
) -> Result<Option<(String, String)>, CliResponse> {
    if !matches!(action, "add" | "remove") {
        return Ok(None);
    }
    let Some(principal) = crate::caller_workspace::principal_from_params(params) else {
        return Ok(None);
    };
    let caller = principal.workspace_uuid.trim().to_string();
    let Some(claim) = params
        .get(crate::caller_workspace::CLIENT_PROJECT_KEY)
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let named: Option<(String, String)> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT id, path FROM projects WHERE path = ?1 OR path = ?2",
            rusqlite::params![claim, format!("{claim}/")],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .ok()
    };
    let Some((named_id, named_path)) = named else {
        return Ok(None);
    };
    if named_id == caller {
        return Ok(None);
    }
    let handle = crate::focus_group_routes::workspace_handle(&named_id);
    if action == "add" {
        if let Some(instance) = own_hire(&caller, &named_id) {
            let to_itself = target
                .and_then(|t| k2_core::connections::resolve_connect_target(t).ok())
                .is_some_and(|t| matches!(t, k2_core::connections::ConnectTarget::Local { ref project_id, .. } if *project_id == caller));
            let caller_path = params.get("project").cloned().unwrap_or_default();
            if to_itself
                || (!caller_path.is_empty()
                    && k2_core::workspace::settings::agents_can_create_connections_for_path(
                        &caller_path,
                    ))
            {
                return Ok(Some((named_path, instance)));
            }
            return Err(refused(
                "403 Forbidden",
                "agents_create_connections_disabled",
                format!(
                    "{handle} is an agent you hired: you may connect it to yourself, and to others only while you may add connections yourself. {}",
                    k2_core::connections::CONNECTIONS_MUTATE_DENIED_HINT
                ),
            ));
        }
    }
    Err(refused(
        "403 Forbidden",
        "connections_other_workspace",
        format!(
            "an agent adds and removes its own connections, and adds them for an agent it hired while \"Let this agent hire agents\" is on; {handle} is neither. A person does it (Settings → Workspaces / Agents → {handle} → Connections, or {} connections add from a terminal outside {}).",
            cli_name!(),
            product_name!()
        ),
    ))
}

fn refused(status: &'static str, code: &str, hint: impl Into<String>) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint.into() } }).to_string(),
    }
}

// ── the Home group routes ─────────────────────────────────────────────

/// Whose groups: the person a credential is, or the owner for an agent.
pub(crate) fn person_of(who: &Who) -> Result<String, CliResponse> {
    match who {
        Who::Owner => Ok(k2_core::notify_prefs::OWNER.to_string()),
        Who::Login { username, .. } => {
            crate::homes_routes::person_for(&crate::notify_routes::Actor::login(username))
        }
        Who::Agent { .. } => Ok(k2_core::notify_prefs::OWNER.to_string()),
        Who::Shell { .. } | Who::Wrong | Who::Invalid => Err(CliResponse::forbidden()),
    }
}

fn needs_person(what: &str) -> CliResponse {
    refused(
        "403 Forbidden",
        NEEDS_PERSON,
        format!(
            "{what} is a person's step: they do it on Home (right-click the agent → Move to group…). An agent places only an agent it hired itself ({} agent hire), while \"Let this agent hire agents\" is on.",
            cli_name!()
        ),
    )
}

/// An agent's placement it may not make itself, naming the values its
/// card asks with (`home-groups.add target= group= person=`, the walls map):
/// the workspace, the group as the agent named it, and the person whose
/// Home it is. Only that person's Allow places it.
fn needs_card(target: &str, group: &str, person: &str) -> CliResponse {
    let mut r = needs_person(&format!("Putting {target} in a Home group"));
    let mut v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    if let Some(e) = v.get_mut("error").and_then(Value::as_object_mut) {
        e.insert("target".into(), json!(target));
        e.insert("group".into(), json!(group));
        e.insert("person".into(), json!(person));
    }
    r.body = v.to_string();
    r
}

/// The Home group routes, by who asks.
pub fn handle(path: &str, who: &Who, is_post: bool, body: &[u8]) -> CliResponse {
    match path {
        HOME_GROUPS if is_post => CliResponse::method_not_allowed(),
        HOME_GROUPS_ADD if !is_post => CliResponse::method_not_allowed(),
        HOME_GROUPS => list(who),
        HOME_GROUPS_ADD => add(who, body),
        _ => CliResponse::not_found(),
    }
}

/// An agent reads its person's group names only while it may hire.
fn agent_may_read(who: &Who) -> bool {
    match who {
        Who::Agent { project_id, .. } => {
            k2_core::workspace::settings::agents_can_hire_agents(project_id)
        }
        _ => true,
    }
}

fn list(who: &Who) -> CliResponse {
    if matches!(who, Who::Shell { .. }) {
        return needs_person("Reading Home groups from a shell tab");
    }
    let person = match person_of(who) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if !agent_may_read(who) {
        return needs_person("Reading your person's Home groups");
    }
    let groups = match read_groups(&person) {
        Ok(g) => g,
        Err(r) => return r,
    };
    CliResponse::ok_json(
        json!({
            "ok": true,
            "person": person,
            "groups": groups.iter().map(|g| json!({ "id": g.id, "name": g.name })).collect::<Vec<_>>(),
            "focusGroupsOn": k2_core::app_settings::load().focus_groups_enabled,
        })
        .to_string(),
    )
}

fn read_groups(person: &str) -> Result<Vec<homes_sync::Group>, CliResponse> {
    let Some(db) = k2_core::db::try_shared() else {
        return Err(refused(
            "503 Service Unavailable",
            "store",
            "the database isn't open",
        ));
    };
    let conn = db.lock();
    if !homes_sync::tables_exist(&conn) {
        return Ok(Vec::new());
    }
    homes_sync::live_groups(&conn, person)
        .map_err(|e| refused("500 Internal Server Error", "store", e.to_string()))
}

fn add(who: &Who, body: &[u8]) -> CliResponse {
    let req: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => {
            return refused(
                "400 Bad Request",
                "usage",
                format!("invalid JSON body: {e}"),
            )
        }
    };
    let dry_run = req.get("dryRun").and_then(Value::as_bool).unwrap_or(false);
    let Some(sel) = text(&req, "group") else {
        return refused(
            "400 Bad Request",
            "usage",
            concat!(
                "name the Home group: {\"group\": \"<name or id>\"} (",
                cli_name!(),
                " agent hire --home-group <group>)"
            ),
        );
    };
    let workspace = text(&req, "workspace");
    if workspace.is_none() && !dry_run {
        return refused(
            "400 Bad Request",
            "usage",
            "name the workspace: {\"workspace\": \"<handle, id or path>\"}",
        );
    }
    if matches!(who, Who::Shell { .. }) {
        return needs_person("Putting an agent in a Home group from a shell tab");
    }
    let person = match person_of(who) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let target = match workspace.as_deref().map(crate::agent_harness::resolve) {
        None => None,
        Some(Ok(t)) => Some(t),
        Some(Err(r)) => return r,
    };
    // The hire covers it, or this agent may not.
    let mut instance: Option<String> = None;
    if let Who::Agent { project_id, .. } = who {
        match &target {
            None if agent_may_read(who) => {}
            None => return needs_person("Putting an agent in a Home group"),
            Some(t) => match own_hire(project_id, &t.id) {
                Some(i) => instance = Some(i),
                None => return needs_card(&t.handle, &sel, &person),
            },
        }
    }
    let Some(db) = k2_core::db::try_shared() else {
        return refused(
            "503 Service Unavailable",
            "store",
            "the database isn't open",
        );
    };
    let group = {
        let conn = db.lock();
        if !homes_sync::tables_exist(&conn) {
            Ok(Err(GroupMiss::NoGroups))
        } else {
            homes_sync::find_group(&conn, &person, &sel)
        }
    };
    let group = match group {
        Err(e) => return refused("500 Internal Server Error", "store", e.to_string()),
        Ok(Ok(g)) => g,
        Ok(Err(GroupMiss::NoGroups)) => {
            return refused(
                "409 Conflict",
                NO_GROUPS,
                format!("{} has no Home groups on this server yet: they come once {} on a computer or phone shows Home for this server. Making one is the person's step.", person_label(&person), product_name!()),
            )
        }
        Ok(Err(GroupMiss::NotFound)) => {
            return refused(
                "404 Not Found",
                "not_found",
                format!("no Home group matches '{sel}' (the person makes one on Home; {} agent hire --dry-run lists none, ask your person which)", cli_name!()),
            )
        }
        Ok(Err(GroupMiss::Ambiguous(names))) => {
            return refused("409 Conflict", "ambiguous", format!("'{sel}' matches more than one Home group: {} (pass the name in full, or the id)", names.join(", ")))
        }
    };
    let gv = json!({ "id": group.id, "name": group.name });
    let Some(t) = target.filter(|_| !dry_run) else {
        let mut v = json!({ "ok": true, "changed": false, "dryRun": true, "group": gv });
        if let Some(w) = workspace {
            v["workspace"] = json!(w);
        }
        return CliResponse::ok_json(v.to_string());
    };
    let Some(server_id) = crate::boot_status::server_id() else {
        return refused(
            "503 Service Unavailable",
            "no_server_id",
            "this server has no server id yet, so Home rows can't name it",
        );
    };
    let address = format!("{}::{server_id}", t.handle);
    let label = k2_core::workspace::display::agent_display_name(&t.path);
    let label = if label.trim().is_empty() {
        t.handle.clone()
    } else {
        label
    };
    let now = chrono::Utc::now().timestamp_millis();
    let placed = {
        let conn = db.lock();
        homes_sync::place_agent_row(
            &conn,
            &person,
            &group.id,
            &address,
            &label,
            Some(&t.id),
            now,
        )
    };
    match placed {
        Err(e) => refused("500 Internal Server Error", "store", e),
        Ok(Placement::NoSuchGroup) => refused(
            "404 Not Found",
            "not_found",
            format!("the Home group '{}' is gone", group.name),
        ),
        Ok(Placement::AlreadyThere) => CliResponse::ok_json(
            json!({ "ok": true, "changed": false, "group": gv, "workspace": t.handle }).to_string(),
        ),
        Ok(Placement::Placed { cursor }) => {
            let _ = crate::session_events::emit(SessionEvent::HomesChanged {
                person: person.clone(),
                cursor,
            });
            if let (Who::Agent { project_id, .. }, Some(i)) = (who, instance.as_deref()) {
                record(
                    project_id,
                    i,
                    EVENT_HOME,
                    &format!("{} in Home group '{}'", t.handle, group.name),
                );
            }
            CliResponse::ok_json(
                json!({ "ok": true, "changed": true, "group": gv, "workspace": t.handle })
                    .to_string(),
            )
        }
    }
}

fn person_label(person: &str) -> String {
    if person == k2_core::notify_prefs::OWNER {
        "The server's owner".to_string()
    } else {
        person.to_string()
    }
}

#[cfg(test)]
#[path = "hire_placement_tests.rs"]
mod tests;
