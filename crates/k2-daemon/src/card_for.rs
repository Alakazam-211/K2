//! `--for` on a choice card (prd-permission-card-tiers-v1 §5): the card is
//! for one person, and only they answer it.
//!
//! - `--for <login>`: a Connect login of this server (Member or above) who
//!   has allowed this agent to ask them, as a signature to another person
//!   needs (`approval_ask_rules`; the person the agent works for is allowed
//!   unless they blocked it; a block always wins).
//! - `--for app:<app>:<principal id>`: one App user (the room's guest).
//! - `--for room`: any App user in the room.
//!
//! Anyone else sees the card with `canAnswer: false` (`not_for_you`) and is
//! refused 403 `card_not_for_you` at the answer.

use k2_core::overlay::doc::CardFor;
use k2_core::permission::card::Viewer;
use serde_json::json;

use crate::cli_response::CliResponse;

pub(crate) const CODE_NOT_FOR_YOU: &str = "card_not_for_you";
/// A card for one person asked for while the card tiers are off: refused,
/// never posted for everyone (a 200 would say it went to one person).
pub(crate) const CODE_TIERS_OFF: &str = "card_tiers_off";
/// A card for one person asked for while the tiers are on but the owner's
/// `cardForPreview` is off (the default in 0.46.20): refused the same way.
pub(crate) const CODE_PREVIEW_OFF: &str = "card_for_off";

/// The `name` of a room card's "For <name>" line.
pub(crate) const ROOM_NAME: &str = "Everyone in this room";

fn refuse(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse { status, content_type: "application/json", body: json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string() }
}

/// Resolve `--for` for a card on `project_id`'s Thread or room.
pub(crate) fn resolve(spec: &str, project_id: &str) -> Result<CardFor, CliResponse> {
    let spec = spec.trim();
    if spec.eq_ignore_ascii_case("room") {
        return Ok(CardFor { kind: "room".into(), id: project_id.to_string(), name: Some(ROOM_NAME.into()) });
    }
    if let Some(rest) = spec.strip_prefix("app:") {
        let ok = rest.split_once(':').is_some_and(|(app, principal)| !app.is_empty() && !principal.is_empty());
        if !ok {
            return Err(refuse("400 Bad Request", "usage", "--for app:<app>:<principal id> names one App user"));
        }
        return Ok(CardFor { kind: "app_user".into(), id: spec.to_string(), name: None });
    }
    let login = spec;
    let Some(id) = k2_core::connect_users::user_uuid(login).ok().flatten().filter(|i| !i.is_empty()) else {
        return Err(refuse("404 Not Found", "card_for_unknown", "--for names a login on this server, app:<app>:<principal id>, or room"));
    };
    if !matches!(
        k2_core::connect_users::role_for_user(login),
        Some(k2_core::connect_users::Role::Owner | k2_core::connect_users::Role::Admin | k2_core::connect_users::Role::Member)
    ) {
        return Err(refuse("403 Forbidden", "card_for_not_allowed", "that login can't answer cards"));
    }
    let person = crate::approve::people::id_of_login(login).unwrap_or_else(|| id.clone());
    let works_for = crate::approve::people::works_for(login);
    let allowed = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::approve_requests::may_ask(&conn, &person, project_id, works_for).unwrap_or(false)
    };
    if !allowed {
        return Err(refuse(
            "403 Forbidden",
            "card_for_not_allowed",
            "that person hasn't allowed this agent to ask them; they allow it on their own approvals page, or ask without --for",
        ));
    }
    Ok(CardFor { kind: "person".into(), id, name: Some(login.to_string()) })
}

/// May this looker answer a card for `cf`?
pub(crate) fn matches(cf: &CardFor, looker: crate::card_view::Looker<'_>) -> bool {
    use crate::card_view::Looker;
    match (cf.kind.as_str(), looker) {
        ("person", Looker::Person(Viewer::Login { user, .. })) => {
            k2_core::connect_users::user_uuid(user).ok().flatten().is_some_and(|id| id == cf.id)
        }
        ("app_user", Looker::Guest { pass, .. }) => crate::card_audit::Approver::guest(pass).id == cf.id,
        ("room", Looker::Guest { pass, .. }) => pass.has_room(&cf.id),
        // A room card stays answerable by the people today's rules allow.
        ("room", Looker::Person(_)) => true,
        _ => false,
    }
}

/// The answer-record values for `cf`: `(asked_for_kind, asked_for_id)`.
pub(crate) fn asked_for(cf: &CardFor) -> (&'static str, String) {
    match cf.kind.as_str() {
        "person" => ("login", cf.id.clone()),
        "app_user" => ("app_user", cf.id.clone()),
        _ => ("room", cf.id.clone()),
    }
}

/// 409 `card_tiers_off`: `--for` / `--person` while the card tiers are off.
pub(crate) fn tiers_off() -> CliResponse {
    refuse(
        "409 Conflict",
        CODE_TIERS_OFF,
        "per-person cards need card tiers, which are off on this server: ask without it (then anyone who may answer cards in the room can answer), or ask the owner to turn on card tiers",
    )
}

/// The refusal for `--for` / `--person` now, if any: the tiers off, or the
/// owner's `cardForPreview` off. `None`: a card for one person may be asked.
pub(crate) fn refused_now() -> Option<CliResponse> {
    if !k2_core::permission::gate::tiers_on() {
        return Some(tiers_off());
    }
    if !k2_core::permission::gate::card_for_on() {
        return Some(preview_off());
    }
    None
}

/// 409 `card_for_off`: `--for` / `--person` while the owner's preview is off.
pub(crate) fn preview_off() -> CliResponse {
    refuse(
        "409 Conflict",
        CODE_PREVIEW_OFF,
        "cards for one person are a preview, off on this server: ask without it (then anyone who may answer cards in the room can answer)",
    )
}

/// The words a housekeeping close carries (the Steward's R2): the owner or
/// an Admin closed a card that was for someone else.
pub(crate) const HOUSEKEEPING: &str = "Closed by an owner or admin as housekeeping: this card was for someone else";

/// Who may dismiss a card for one person (`POST /cli/thread/void` by a
/// person; the Steward's R2): the person it is for, as any card; the owner
/// token or an Owner/Admin login as housekeeping, the close's reason then
/// saying so; anyone else (another App user, a Member) is refused 403
/// `card_not_for_you`. A card with no `for`, or one that can't be read
/// (the close itself then fails), keeps `reason` as given. Returns the
/// reason the close carries.
pub(crate) fn dismiss_reason(
    conversation_id: &str,
    room: &str,
    card_id: &str,
    skin: Option<&k2_core::skin::SkinPass>,
    session_author: &str,
    reason: Option<String>,
) -> Result<Option<String>, CliResponse> {
    let Some(doc) = k2_core::overlay::get_thread_doc(conversation_id, card_id).ok().flatten() else { return Ok(reason) };
    let cf = doc.choice.as_ref().and_then(|c| c.card_for.as_ref()).or_else(|| doc.secret.as_ref().and_then(|s| s.card_for.as_ref()));
    let Some(cf) = cf else { return Ok(reason) };
    let viewer = crate::permission::view::viewer_of_login(if crate::session_author::is_owner_token(session_author) { "owner" } else { session_author });
    let looker = match skin {
        Some(p) => crate::card_view::Looker::Guest { pass: p, room },
        None => crate::card_view::Looker::Person(&viewer),
    };
    if matches(cf, looker) {
        return Ok(reason);
    }
    let housekeeper = skin.is_none() && (matches!(viewer, Viewer::OwnerToken) || matches!(&viewer, Viewer::Login { role, .. } if role == "owner" || role == "admin"));
    if !housekeeper {
        return Err(not_for_you());
    }
    let label = match reason {
        Some(r) => format!("{HOUSEKEEPING}: {r}"),
        None => HOUSEKEEPING.to_string(),
    };
    Ok(Some(label.chars().take(k2_core::overlay::CLOSE_REASON_MAX_CHARS).collect()))
}

/// 403 `card_not_for_you`.
pub(crate) fn not_for_you() -> CliResponse {
    refuse("403 Forbidden", CODE_NOT_FOR_YOU, "this card is for someone else; only they answer it")
}
