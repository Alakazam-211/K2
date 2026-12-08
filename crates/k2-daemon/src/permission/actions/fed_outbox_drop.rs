//! `fed.outbox.drop id=` (0.47.1): an agent asks a person on a card to take
//! one queued message out of this server's federation outbox, the card for
//! `k2 fed outbox drop <id>`.
//!
//! The route (`POST /cli/federation/outbox/drop`,
//! [`crate::federation_outbox::drop_route`]) is the owner's or an Admin
//! login's and refuses every agent passport with `owner_only`. With cards
//! on, that refusal ends with this card's Ask with: line (the walls' row
//! on the route). Narrowing housekeeping (the owner-card sweep's "card, no
//! presence"): Admin floor, one click. Allow runs the route's own drop as
//! the person who tapped ([`crate::federation_outbox::drop_card`]), with
//! the same checks, recorded with who asked and `via=permission-card`.
//! Deny changes nothing.
//!
//! The words come from the id alone, so they hold from the ask to the
//! click. Where the message goes (the server and the agent) and how long
//! it has waited are the card's values, read fresh whenever it is drawn.
//! A message that left the queue between the ask and the click (delivered,
//! dead-lettered, or dropped already) is stale: nothing is dropped.
//!
//! **Scope (the Kessel Steward, 0.47.2):** on the card an agent drops only
//! a message its OWN workspace sent. Another workspace's message, or a
//! person's (the owner's own send), is refused `not_your_message` at the
//! ask and again at the click: one agent must not silently stop another's
//! mail. Owners and Admins still drop any message directly (`k2 fed outbox
//! drop`).

use k2_core::cli_name;
use k2_core::federation::outbox;
use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof, SettingsRef, Undo, Wall,
    WallCoverage, WallMatch, WallMethod, Words,
};

use super::held::text_param;
use super::switches::{applied, route_floor};
use crate::sidecar_routes::Caller;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::federation_outbox::DROP_ROUTE;

pub(crate) const ACTION: &str = "fed.outbox.drop";

const PARAMS: &[ParamSpec] = &[ParamSpec { key: "id", kind: ParamKind::Text, required: true, list: false, choices: &[] }];

pub(crate) static OUTBOX_DROP: ActionSpec = ActionSpec {
    id: ACTION,
    area: Area::Misc,
    params: PARAMS,
    floor: Floor::Admin,
    direction: Direction::Tighten,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "This server's outbox to other servers",
        what_changes: "Take message {id} out of this server's outbox to other servers",
        consequences: concat!(
            "Approving stops delivery of that one queued message: it is kept as dead-lettered, not sent. ",
            "The agent that sent it is told, and the messages queued behind it for the same server go now. ",
            "It can't be put back in the queue; its sender can send it again (",
            cli_name!(),
            " fed outbox dead lists it)."
        ),
        scope: "message {id}, for the server it was going to",
        duration: "for good",
        retry: "",
    },
    undo: Undo::None,
    settings: SettingsRef { page: "network", path: concat!(cli_name!(), " fed outbox drop <id> (the owner or an Admin, in a terminal outside the agent)") },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: DROP_ROUTE,
        method: WallMethod::Post,
        params: &[("id", ParamFrom::Body("/id"))],
    }],
    coverage: WallCoverage::PrefixOnly,
    form: None,
    machine_hints: &[],
};

/// The asked message as it is now, or why the card no longer holds.
fn asked(ctx: &Ctx) -> Result<outbox::OutboxItem, String> {
    let id = text_param(ctx, "id").ok_or(concat!("name the message: id=<id> (", cli_name!(), " fed outbox shows the head's id)"))?;
    outbox::find_queued(id).map_err(|e| match e {
        outbox::FindError::BadId => format!("'{id}' is not a message id: give the whole id or its first {} characters", outbox::MIN_ID_PREFIX),
        outbox::FindError::NotFound => format!("no queued message {id}: it was delivered or already left the queue"),
        outbox::FindError::Ambiguous(n) => format!("{n} queued messages start with {id}: give more of the id"),
    })
}

/// The refusal's code when the message isn't the asking agent's own.
pub(crate) const NOT_YOURS: &str = "not_your_message";

/// True when the asking workspace sent `item`.
fn is_own(ctx: &Ctx, item: &outbox::OutboxItem) -> bool {
    crate::federation_outbox::sender_of(&item.bytes).as_deref() == Some(ctx.workspace_id.as_str())
}

fn not_yours(id: &str) -> String {
    format!(
        concat!(
            "message {} wasn't sent by this agent: an agent's card drops only its own messages. ",
            "The server's owner or an Admin can drop it (", cli_name!(), " fed outbox drop <id>)"
        ),
        id
    )
}

fn check(ctx: &Ctx) -> Check {
    if !k2_core::federation::enabled() {
        return Check::Moved("Connect agents across servers is off on this server".into());
    }
    match asked(ctx) {
        Ok(item) if is_own(ctx, &item) => Check::Needed,
        Ok(item) => Check::Unavailable { code: NOT_YOURS, why: not_yours(&item.msg_uuid) },
        Err(why) => Check::Moved(why),
    }
}

/// As the person who tapped, through the route's own drop, with the asking
/// agent recorded beside it (`askedBy`, `via=permission-card`).
fn apply(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    if !k2_core::federation::enabled() {
        return Applied::Refused { code: "federation_off".into(), message: "Connect agents across servers is off on this server".into() };
    }
    let item = match asked(ctx) {
        Ok(i) => i,
        Err(m) => return Applied::Refused { code: "stale".into(), message: m },
    };
    // Checked again at the click: only the asking agent's own message.
    if !is_own(ctx, &item) {
        return Applied::Refused { code: NOT_YOURS.into(), message: not_yours(&item.msg_uuid) };
    }
    let actor = match route_floor(who, DROP_ROUTE) {
        Ok(Caller::Owner) => "owner-token".to_string(),
        Ok(Caller::Login { username }) => format!("user:{username}"),
        // Not a person: an agent never drops another's message by itself.
        Ok(_) => return Applied::Refused { code: "owner_only".into(), message: "a person on this server answers this card".into() },
        Err(r) => return applied(&r, ""),
    };
    let asked_by = format!("agent:{}", ctx.workspace_handle);
    let body = serde_json::json!({ "id": item.msg_uuid }).to_string();
    let r = crate::federation_outbox::drop_card(body.as_bytes(), &actor, &asked_by);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or(serde_json::Value::Null);
    let left = v["queued"].as_u64().unwrap_or(0);
    applied(
        &r,
        format!(
            "Message {} is out of the outbox (kept as dead-lettered); {}.",
            item.msg_uuid,
            match left {
                0 => "nothing else is queued for that server".to_string(),
                1 => "the 1 message behind it goes now".to_string(),
                n => format!("the {n} messages behind it go now"),
            }
        ),
    )
}

/// The card's values beyond the id: where the message goes and how long it
/// has waited. Shown, not hashed.
pub(crate) fn card_values(action: &str, ctx: &Ctx) -> Vec<k2_core::permission::card::KeyValue> {
    if action != ACTION {
        return Vec::new();
    }
    let Ok(item) = asked(ctx) else { return Vec::new() };
    let host = k2_core::federation::PeerStore::load()
        .ok()
        .and_then(|s| s.get(&item.peer_fingerprint).map(crate::federation_routes::peer_host))
        .unwrap_or_default();
    let waited = (chrono::Utc::now() - item.signal_at).num_minutes().max(0);
    vec![
        k2_core::permission::card::KeyValue { key: "to server".into(), value: host },
        k2_core::permission::card::KeyValue { key: "waiting".into(), value: format!("{waited} min") },
    ]
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &OUTBOX_DROP, check, apply }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    Vec::new()
}

#[cfg(test)]
#[path = "fed_outbox_drop_tests.rs"]
mod tests;
