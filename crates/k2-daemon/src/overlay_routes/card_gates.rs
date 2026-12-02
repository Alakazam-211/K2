//! Who may answer or dismiss a card K2 presents (an action card): the
//! person gates, by card (moved out of `overlay_routes.rs` as is, for the
//! line ratchet).

use super::*;

/// 403 `action_card_person_only`.
pub(super) fn action_card_person_only(hint: &str) -> CliResponse {
    // The no-card feedback flag (0.46.18), as on `desktop_people_only`.
    let mut body = serde_json::json!({
        "ok": false,
        "error": { "code": "action_card_person_only", "hint": hint },
    });
    if let (serde_json::Value::Object(o), serde_json::Value::Object(x)) =
        (&mut body, k2_core::permission::request::feedback_fields())
    {
        o.extend(x);
    }
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: body.to_string(),
    }
}

/// Who may answer or dismiss a settings (action) card: the person, at the
/// floor of the Settings control it stands in for. Never wider than
/// Settings: "It's mine" there takes the owner token only, so a card takes
/// the owner token or an Owner Connect login (the phone, the web). An agent
/// passport (its own or another workspace's), a K2 terminal cell, a Garden
/// widget, an App guest, an Admin or a Member login is refused. `verb`:
/// "answers" or "dismisses" (the refusals also say "only you answer it":
/// [`base_form`]). The daemon's own replace (a newer change voids the
/// waiting card) never comes through a route, so it isn't checked here.
pub(crate) fn require_action_card_person(
    params: &HashMap<String, String>,
    session_author: &str,
    verb: &str,
) -> Result<(), CliResponse> {
    refuse_action_card_non_person(params, verb)?;
    // The owner token (no login can carry its author string), or an
    // Owner-role login whose name isn't reserved.
    let owner = crate::session_author::is_owner_token(session_author)
        || (!k2_core::connect_users::is_reserved_username(session_author)
            && matches!(
                k2_core::connect_users::role_for_user(session_author),
                Some(k2_core::connect_users::Role::Owner)
            ));
    if !owner {
        return Err(action_card_person_only(&format!(
            "only this server's owner {verb} a settings card (the same people as Settings → Gardens → Local Data)"
        )));
    }
    Ok(())
}

/// [`require_action_card_person`] for the Keep-as-mine card
/// ([`crate::action_cards::KEEP_WIDGET`]): its Settings control is a
/// GardenOwner one, so the answerer is the Garden's owner PERSON (the owner
/// token or a login the owner linked, whatever its role), through
/// `zen_routes::garden_owner_may`, the same check its apply runs (GP-B1).
/// Another person's unlinked Owner-role login is refused.
pub(crate) fn require_garden_owner_card_person(
    params: &HashMap<String, String>,
    session_author: &str,
    verb: &str,
) -> Result<(), CliResponse> {
    refuse_action_card_non_person(params, verb)?;
    // `owner` is the owner token's author alone (session_author); an old
    // login with a reserved name answers as nobody.
    let Some(caller) = crate::zen_routes::garden_card_caller(session_author) else {
        return Err(action_card_person_only(&format!(
            "a login with a reserved name ('owner' or 'agent') can't answer this card; remove it in Settings → Admin Access, then the owner {verb} this card"
        )));
    };
    if !crate::zen_routes::garden_owner_may(&caller, None) {
        return Err(action_card_person_only(&format!(
            "only this server's owner {verb} this card (the owner token or a login the owner linked, as in Settings → Gardens → Local Data)"
        )));
    }
    Ok(())
}

/// The person gate of a K2 action card (answer or dismiss): Keep as mine
/// the Garden's owner; the email card an owner or admin; others the owner.
pub(super) fn action_card_gate(
    action: &overlay::CardAction,
    params: &HashMap<String, String>,
    session_author: &str,
    verb: &str,
) -> Result<(), CliResponse> {
    if action.id == crate::action_cards::KEEP_WIDGET {
        return require_garden_owner_card_person(params, session_author, verb);
    }
    if action.id == crate::mail::send_card::ACTION {
        refuse_action_card_non_person(params, verb)?;
        return crate::mail::send_card::require_admin(session_author, verb)
            .map_err(|h| action_card_person_only(&h));
    }
    require_action_card_person(params, session_author, verb)
}

/// Settings (action) cards are answered by people only (§6.1): an agent
/// passport (its own or another workspace's), a K2 terminal cell, a Garden
/// widget and an App guest are refused, whatever the floor.
pub(super) fn refuse_action_card_non_person(
    params: &HashMap<String, String>,
    verb: &str,
) -> Result<(), CliResponse> {
    let passport = principal_is_bound(params)
        || crate::caller_workspace::principal_from_params(params).is_some()
        || params.contains_key("cell_session_id");
    if passport {
        return Err(action_card_person_only(&format!(
            "this card changes your settings, so only you {} it (the Thread tab, an owner login); an agent or a {PRODUCT_NAME} terminal never can",
            base_form(verb)
        )));
    }
    if params.contains_key("origin") {
        return Err(action_card_person_only(&format!(
            "a Garden widget never {verb} a settings card; do it in the Thread"
        )));
    }
    if request_skin().is_some() {
        // §10.4: an App user (whatever its App role) never answers an admin
        // card; `required` says who does.
        let mut r = action_card_person_only(&format!("an App guest never {verb} a settings card"));
        if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&r.body) {
            v["error"]["required"] = serde_json::json!("admin");
            r.body = v.to_string();
        }
        return Err(r);
    }
    Ok(())
}
