//! `chat.refresh-other target= notes= mode=` (prd-permission-card-tiers-v1
//! §6.2): an agent asks a person to refresh ANOTHER agent's pinned chat.
//! `k2 agent refresh <B>` from workspace A is refused with
//! `chat_refresh_other_needs_person` when A manages B (A hired B, or "Let this
//! agent manage agents" is on for A) and A's permission cards are on; that
//! refusal keeps A's note in B's folder and hands the card its hash. Every
//! other agent gets `other_workspace`, which can't be requested.
//!
//! - **Who answers:** the route's floor, an Admin (the owner token, an Owner
//!   or an Admin login). Proof: a click.
//! - **Once, always.** Options are Allow and Deny only: there is no standing
//!   switch for refreshing another agent, and a standing one would let a
//!   manager end another agent's work at will.
//! - **On Allow:** the route's own entry ([`crate::chat_refresh::handle`]) as
//!   the person who clicked, for B, with the note and mode on the card.
//! - **Stale:** B gone, B is the asker, the asker no longer manages B, B runs
//!   a custom program, or the kept note changed (the card's text hash covers
//!   it).
//! - **One open ask per target:** a second ask for B, from any asker or B's
//!   own `chat.refresh`, is refused while one is open ([`gate_ask`]), or two
//!   Allows would restart B's chat twice.
//! - **The turns:** the `[permission:]` outcome goes to the asker (A). B's new
//!   chat is told by the refresh itself.

use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef,
    Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use k2_core::permission::request::PermissionRequest;
use k2_core::workspace::canonical_swap::{normalize_harness, read_refresh_note};
use serde_json::{json, Map, Value};

use super::held::{error_of, route_floor, text_param};
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::agent_harness::Target;
use crate::chat_refresh::{Manages, NEEDS_PERSON_OTHER, OTHER_CARD_ACTION as ACTION, ROUTE};
use crate::cli_response::CliResponse;
use k2_core::brand::CLI_NAME;
use k2_core::product_name;

/// The refusal names the workspace and carries the kept note's hash.
const WALL_PARAMS: &[(&str, ParamFrom)] = &[
    ("target", ParamFrom::Response("/error/workspace")),
    ("notes", ParamFrom::Response("/error/notes")),
    ("mode", ParamFrom::Response("/error/mode")),
];

pub(crate) static REFRESH_OTHER: ActionSpec = ActionSpec {
    id: ACTION,
    area: Area::Misc,
    params: &[
        ParamSpec { key: "target", kind: ParamKind::Workspace, required: true, list: false, choices: &[] },
        ParamSpec { key: "notes", kind: ParamKind::Text, required: false, list: false, choices: &[] },
        ParamSpec { key: "mode", kind: ParamKind::Choice, required: false, list: false, choices: &["recent", "full"] },
    ],
    floor: Floor::Admin,
    direction: Direction::Loosen,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "Refresh {target}'s pinned chat",
        what_changes: "Start a new {harness} pinned chat for {target} that carries on from this one",
        consequences: concat!(product_name!(), " ends {target}'s current chat and starts a new one that gets only a summary of it and {ws}'s note. Anything {target} is doing right now stops, and secrets kept for that session end. Files aren't touched. The old chat stays in Chat history; the Thread, messages and heartbeats on the pinned chat carry on in the new chat. Sidecars keep running. {ws} asked for it because {manages}. {note}"),
        scope: "{target}",
        duration: "once",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "workspaces/{target}/permissions", path: "Settings → Workspaces / Agents → {target} → Permissions" },
    walls: &[Wall { matches: WallMatch::Code { status: 403, code: NEEDS_PERSON_OTHER }, route_prefix: ROUTE, method: WallMethod::Post, params: WALL_PARAMS }],
    coverage: WallCoverage::Code,
    form: None,
    machine_hints: &[],
};

/// How much of the note the card shows.
const NOTE_PREVIEW_CHARS: usize = 300;

/// The named workspace, resolved as the route resolves it.
fn target_of(params: &Map<String, Value>) -> Result<Target, String> {
    let token = params.get("target").and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).ok_or("name the workspace: target=<workspace>")?;
    crate::agent_harness::resolve(token).map_err(|r| {
        let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
        error_of(&v, "workspace_not_found").1
    })
}

/// The note on the card: a kept one by its hash (in B's folder), else the
/// words themselves.
fn note_of(ctx: &Ctx, path: &str) -> Result<Option<String>, String> {
    match text_param(ctx, "notes") {
        None => Ok(None),
        Some(v) if crate::permission::routes::is_content_hash(v) => read_refresh_note(path, v).map(Some),
        Some(v) => Ok(Some(v.to_string())),
    }
}

/// Why the asker may ask, in the card's words.
fn manages_words(m: Option<Manages>, target: &str) -> String {
    match m {
        Some(Manages::Hired) => format!("it hired {target}"),
        Some(Manages::MayManageAgents) => "it may manage agents".to_string(),
        None => format!("it said it manages {target}, which it no longer does"),
    }
}

/// `{harness}`, `{manages}` and `{note}` for the words: fixed in the card's
/// text hash, so a chat moved to another harness, a manager that no longer
/// manages, or a changed note makes the card stale.
pub(crate) fn with_computed(action: &str, ctx: &Ctx) -> Option<Ctx> {
    if action != ACTION {
        return None;
    }
    let mut out = ctx.clone();
    let shown_target = text_param(ctx, "target").unwrap_or("that workspace").to_string();
    let (harness, manages, note) = match target_of(&ctx.params) {
        Ok(t) => {
            let harness = crate::agent_harness::current_harness(&t.id, &t.path);
            let manages = manages_words(crate::chat_refresh::manages(&ctx.workspace_id, &t.id), &shown_target);
            let note = match note_of(ctx, &t.path) {
                Ok(Some(body)) => {
                    let one_line = body.split_whitespace().collect::<Vec<_>>().join(" ");
                    let shown: String = one_line.chars().take(NOTE_PREVIEW_CHARS).collect();
                    let more = one_line.chars().count().saturating_sub(NOTE_PREVIEW_CHARS);
                    if crate::permission::routes::secret_shaped(&shown) {
                        format!("{}'s note for the new chat isn't shown here because it may hold a secret.", ctx.workspace_handle)
                    } else if more > 0 {
                        format!("{}'s note for the new chat: \"{shown}…\" ({more} more characters).", ctx.workspace_handle)
                    } else {
                        format!("{}'s note for the new chat: \"{shown}\"", ctx.workspace_handle)
                    }
                }
                Ok(None) => format!("{} left no note for the new chat.", ctx.workspace_handle),
                Err(why) => why,
            };
            (harness, manages, note)
        }
        Err(why) => ("replacement".to_string(), manages_words(None, &shown_target), why),
    };
    out.params.insert("harness".into(), json!(harness));
    out.params.insert("manages".into(), json!(manages));
    out.params.insert("note".into(), json!(note));
    Some(out)
}

/// The card shows the note in its words, never the hash that names it.
pub(crate) fn hides_value(action: &str, key: &str) -> bool {
    action == ACTION && key == "notes"
}

/// The open asks that would refresh `target_id`'s chat: its own
/// `chat.refresh`, and any workspace's `chat.refresh-other` naming it.
pub(crate) fn open_for_target(target_id: &str) -> Result<Vec<PermissionRequest>, String> {
    let open = crate::permission::store::open(None)?;
    Ok(open
        .into_iter()
        .filter(|r| match r.action.as_str() {
            crate::chat_refresh::CARD_ACTION => r.workspace_id == target_id,
            ACTION => r.params.as_object().and_then(|p| target_of(p).ok()).is_some_and(|t| t.id == target_id),
            _ => false,
        })
        .collect())
}

/// The 409 for a second ask while one is open for the same chat.
pub(crate) fn already_asked(other: &PermissionRequest, target: &str) -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: json!({ "ok": false, "error": {
            "code": "chat_refresh_already_asked",
            "hint": format!(
                "a refresh of {target}'s pinned chat is already asked ({}, by {}). One at a time: two Allows would restart it twice. Wait for that card, or, if it is yours, `{CLI_NAME} permission cancel {}` and ask again.",
                other.display_id(),
                crate::permission::present::workspace_handle(&other.workspace_id),
                other.display_id()
            ),
            "open": other.display_id(),
        } })
        .to_string(),
    }
}

/// One open ask per target: a second `chat.refresh-other` for B, from any
/// asker, with anything but the very same ask (the request route then answers
/// `already_pending` with it), or while B's own `chat.refresh` is open.
pub(crate) fn gate_ask(action: &str, workspace_id: &str, session_id: &str, values: &Map<String, Value>, params_hash: &str) -> Result<(), CliResponse> {
    if action != ACTION {
        return Ok(());
    }
    // The route refuses a sandboxed asker (`may_ask_for_other`); so does
    // its card.
    if crate::chat_refresh::session_sandboxed(session_id) {
        return Err(crate::permission::answer::named_err(
            403,
            crate::chat_refresh::MAIN_ONLY,
            "a sandboxed session can't ask to refresh another workspace's chat: ask from the agent's main session",
        ));
    }
    // A target that doesn't resolve is the check's to refuse (bad_params).
    let Ok(target) = target_of(values) else {
        return Ok(());
    };
    let open = open_for_target(&target.id).map_err(|e| crate::permission::answer::named_err(500, "db", &e))?;
    let this_very_ask = |r: &PermissionRequest| r.action == ACTION && r.workspace_id == workspace_id && r.params_hash == params_hash;
    if let Some(other) = open.iter().find(|r| !this_very_ask(r)) {
        return Err(already_asked(other, &target.handle));
    }
    Ok(())
}

fn check(ctx: &Ctx) -> Check {
    let target = match target_of(&ctx.params) {
        Ok(t) => t,
        Err(why) => return Check::Moved(why),
    };
    if target.id == ctx.workspace_id {
        return Check::Moved(format!(
            "{} is your own workspace: run `{CLI_NAME} agent refresh` (or ask for chat.refresh) instead",
            target.handle
        ));
    }
    if crate::chat_refresh::manages(&ctx.workspace_id, &target.id).is_none() {
        return Check::Moved(format!(
            "{} doesn't manage {}: it didn't hire it (as {} recorded) and \"Let this agent manage agents\" is off, so it can't ask to refresh its chat",
            ctx.workspace_handle,
            target.handle,
            k2_core::brand::PRODUCT_NAME
        ));
    }
    let current = crate::agent_harness::current_harness(&target.id, &target.path);
    if normalize_harness(&current).is_err() {
        return Check::Moved(format!("{} runs on {current}, a custom program, so there is no chat to refresh", target.handle));
    }
    match note_of(ctx, &target.path) {
        Ok(Some(n)) if crate::permission::routes::secret_shaped(&n) => Check::Moved(super::chat_refresh::note_holds_secret(&ctx.workspace_handle)),
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

/// Through the route's own entry, as the person who clicked.
fn apply(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if let Err(refused) = route_floor(ROUTE, who) {
        return refused;
    }
    let target = match target_of(&ctx.params) {
        Ok(t) => t,
        Err(why) => return Applied::Refused { code: "bad_params".into(), message: why },
    };
    let notes = match note_of(ctx, &target.path) {
        Ok(n) => n.unwrap_or_default(),
        Err(why) => return Applied::Refused { code: "bad_params".into(), message: why },
    };
    let caller = match who {
        Answerer::AdminAgent(a) => crate::sidecar_routes::Caller::AdminAgent(a.clone()),
        Answerer::OwnerToken => crate::sidecar_routes::Caller::Owner,
        Answerer::Login { user, .. } => crate::sidecar_routes::Caller::Login { username: user.clone() },
    };
    let body = json!({ "workspace": target.id, "notes": notes, "mode": text_param(ctx, "mode").unwrap_or("recent") });
    let r = crate::chat_refresh::handle(body.to_string().as_bytes(), &caller, "permission-card");
    let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
    if !r.status.starts_with("200") {
        let (code, message) = error_of(&v, "chat_refresh_refused");
        return Applied::Refused { code, message };
    }
    let harness = v["harness"].as_str().unwrap_or("its harness");
    let delivered = if v["messageDelivered"] == true {
        "It got the summary and your note."
    } else {
        "The summary didn't reach it: it's in its handoff file."
    };
    Applied::Done {
        message: format!("{}'s pinned chat started again on {harness}. {delivered} The old chat is in its Chat history.", target.handle),
    }
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &REFRESH_OTHER, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "chat_refresh_other_tests.rs"]
mod tests;
