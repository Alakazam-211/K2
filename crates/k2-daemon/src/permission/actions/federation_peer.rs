//! `federation.peer-unpair peer=` and `federation.peer-block peer=`
//! (0.47.2, Kessel Steward 12-07): an agent asks a person on a card to
//! unpair or block a server paired with this one, the cards for
//! `k2 connections unpair|block <server>`.
//!
//! The routes (`federation_peer_revoke`) are the owner's and admins'; an
//! agent is refused `owner_only`, and with its cards on that refusal ends
//! with this card's Ask with: line (the walls' rows on
//! `POST /cli/federation/peers/unpair|block`, the peer from the body).
//! Both narrow what this server trusts, so one click, no presence (the
//! owner-card sweep's "card, no presence" row). Allow runs the route's own
//! change as the person who tapped, recorded with who asked
//! (`askedBy=agent:<handle> via=permission-card`). Deny changes nothing.
//!
//! The server is pinned at the ask: [`pin`] stores the fingerprint the
//! name matched (`peerFp`, never a value the agent may send). At the click
//! a name that now matches another key, or none, is stale.
//!
//! Unblock has no card: it gives a server back its trust without a
//! pairing (the sweep's "trust roots" row), so a person does it.

use k2_core::federation::{PeerStore, PeerTrust};
use k2_core::permission::catalog::{
    ActionSpec, Area, Direction, Expiry, Floor, Grant, NeverReason, NotCardable, NotCardableSpec, ParamFrom, ParamKind, ParamSpec, Proof,
    SettingsRef, Undo, Wall, WallCoverage, WallMatch, WallMethod, Words,
};
use k2_core::cli_name;
use serde_json::{json, Map, Value};

use super::held::text_param;
use super::{Answerer, Applied, Check, Ctx, Registered};
use crate::federation_peer_revoke::{Verb, BLOCK_ROUTE, UNPAIR_ROUTE};

pub(crate) const UNPAIR_ACTION: &str = "federation.peer-unpair";
pub(crate) const BLOCK_ACTION: &str = "federation.peer-block";

/// The asked server's fingerprint, pinned at the ask ([`pin`]). Not a
/// catalog param, so an agent can never send it.
pub(crate) const PINNED_FP: &str = "peerFp";

const PARAMS: &[ParamSpec] = &[ParamSpec { key: "peer", kind: ParamKind::Peer, required: true, list: false, choices: &[] }];

const SETTINGS: SettingsRef = SettingsRef {
    page: "connections",
    path: concat!("Settings → Network → Connected Servers, or ", cli_name!(), " connections unpair|block <server> (the owner or an admin)"),
};

const UNPAIR_SPEC: ActionSpec = ActionSpec {
    id: UNPAIR_ACTION,
    area: Area::Box,
    params: PARAMS,
    floor: Floor::Admin,
    direction: Direction::Tighten,
    grant: Grant::OneTime,
    proof: Proof::Click,
    expiry: Expiry::STANDARD,
    words: Words {
        setting: "Servers paired with this one",
        what_changes: "Unpair {peer} from this server",
        consequences: concat!(
            "Approving forgets the pairing with {peer}: this server takes no more requests from it, every agent's messages still ",
            "queued to it are refused, secret handoffs with it still waiting are cancelled, and a pairing with it that is half done ends. Saved connections to its agents stay, marked not paired. Compute shares with that server keep running until you remove them. ",
            "The two owners can pair again later (",
            cli_name!(),
            " fed pair-start)."
        ),
        scope: "{peer}, for every workspace on this server",
        duration: "until the two owners pair again",
        retry: "",
    },
    undo: Undo::None,
    settings: SETTINGS,
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: UNPAIR_ROUTE,
        method: WallMethod::Post,
        params: &[("peer", ParamFrom::Body("/peer"))],
    }],
    coverage: WallCoverage::PrefixOnly,
    form: None,
    machine_hints: &[],
};

pub(crate) static UNPAIR: ActionSpec = UNPAIR_SPEC;

pub(crate) static BLOCK: ActionSpec = ActionSpec {
    id: BLOCK_ACTION,
    words: Words {
        setting: "Servers paired with this one",
        what_changes: "Block {peer} on this server",
        consequences: concat!(
            "Approving blocks {peer}: this server refuses every request from it and sends nothing to it, even if it pairs again, ",
            "until the owner or an admin unblocks it. Every agent's messages still queued to it are refused, and secret handoffs with it still waiting are cancelled. Compute shares with that server keep running until you remove them. ",
            "Unblocking is a person's step (",
            cli_name!(),
            " connections unblock), never a card."
        ),
        scope: "{peer}, for every workspace on this server",
        duration: "until the owner or an admin unblocks it",
        retry: "",
    },
    walls: &[Wall {
        matches: WallMatch::Code { status: 403, code: "owner_only" },
        route_prefix: BLOCK_ROUTE,
        method: WallMethod::Post,
        params: &[("peer", ParamFrom::Body("/peer"))],
    }],
    ..UNPAIR_SPEC
};

static NOT_CARDABLE: &[NotCardableSpec] = &[NotCardableSpec {
    id: "federation.peer-unblock",
    area: Area::Box,
    why: NotCardable::Never { reason: NeverReason::BoxLevel },
    r#where: UNBLOCK_WHERE,
}];

/// Where a person unblocks a server (the walls' row on the unblock route).
pub(crate) const UNBLOCK_WHERE: &str =
    concat!("the owner or an admin does this, in a terminal outside the agent: ", cli_name!(), " connections unblock <server>");

fn verb_of(action: &str) -> Option<Verb> {
    match action {
        UNPAIR_ACTION => Some(Verb::Unpair),
        BLOCK_ACTION => Some(Verb::Block),
        _ => None,
    }
}

/// At the ask, after the values are checked: pin the fingerprint the
/// asked name matches (`peerFp`). Nothing for any other action, or a name
/// that matches no server or two (the check then refuses the ask).
pub(crate) fn pin(action: &str, values: &mut Map<String, Value>) {
    if verb_of(action).is_none() {
        return;
    }
    let Some(sel) = values.get("peer").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string) else {
        return;
    };
    let Ok(store) = PeerStore::load() else { return };
    if let Ok(p) = crate::federation_peer_revoke::resolve(&store, &sel) {
        values.insert(PINNED_FP.into(), json!(p.fingerprint));
    }
}

/// The asked server as it is now, or why the card no longer holds.
fn asked(ctx: &Ctx) -> Result<k2_core::federation::FederationPeer, String> {
    let sel = text_param(ctx, "peer").ok_or(concat!("name the server: peer=<host> (", cli_name!(), " fed peers)"))?;
    let store = PeerStore::load().map_err(|e| format!("the paired servers can't be read: {e}"))?;
    let peer = crate::federation_peer_revoke::resolve(&store, sel).map_err(|r| r.hint)?;
    match text_param(ctx, PINNED_FP) {
        Some(fp) if fp == peer.fingerprint => Ok(peer),
        Some(_) => Err(format!("{sel} names a different server than when this was asked (its key changed); ask again")),
        None => Err(format!("no paired server matched '{sel}' when this was asked")),
    }
}

fn check_block(ctx: &Ctx) -> Check {
    match asked(ctx) {
        Ok(p) if p.trust == PeerTrust::Blocked => Check::AlreadyDone,
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

fn check_unpair(ctx: &Ctx) -> Check {
    match asked(ctx) {
        Ok(p) if p.trust == PeerTrust::Blocked => {
            Check::Moved(format!("{} is blocked; unpairing it would lift the block, so it stays blocked", crate::federation_routes::peer_host(&p)))
        }
        Ok(_) => Check::Needed,
        Err(why) => Check::Moved(why),
    }
}

/// The person who tapped, as the routes' own floor: the owner token or an
/// Owner or Admin login. A K5 Admin Agent never changes federation trust.
fn actor(who: &Answerer) -> Result<String, Applied> {
    match who {
        Answerer::OwnerToken => Ok("owner-token".into()),
        Answerer::Login { user, .. } => match k2_core::connect_users::role_for_user(user) {
            Some(r) if r >= k2_core::connect_users::Role::Admin => Ok(format!("user:{user}")),
            _ => Err(Applied::Refused { code: "role_required".into(), message: "the owner or an admin answers this".into() }),
        },
        Answerer::AdminAgent(_) => {
            Err(Applied::Refused { code: "person_only".into(), message: "a person answers this: an agent never changes which servers this one trusts".into() })
        }
    }
}

fn apply_verb(verb: Verb, ctx: &Ctx, who: &Answerer) -> Applied {
    let peer = match asked(ctx) {
        Ok(p) => p,
        Err(m) => return Applied::Refused { code: "stale".into(), message: m },
    };
    let actor = match actor(who) {
        Ok(a) => a,
        Err(a) => return a,
    };
    let asked_by = format!("agent:{}", ctx.workspace_handle);
    match crate::federation_peer_revoke::run_as(verb, &actor, Some(&asked_by), &peer.fingerprint, Some(&peer.fingerprint)) {
        Ok(v) => Applied::Done { message: v["message"].as_str().unwrap_or_default().to_string() },
        Err(r) => Applied::Refused { code: r.code.to_string(), message: r.hint },
    }
}

fn apply_unpair(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    apply_verb(Verb::Unpair, ctx, who)
}

fn apply_block(ctx: &Ctx, who: &Answerer, _confirm: Option<&str>) -> Applied {
    apply_verb(Verb::Block, ctx, who)
}

/// The card's values beyond the asked name: the server's host, its
/// fingerprint and its trust now. Shown, not hashed.
pub(crate) fn card_values(action: &str, ctx: &Ctx) -> Vec<k2_core::permission::card::KeyValue> {
    if verb_of(action).is_none() {
        return Vec::new();
    }
    let Ok(p) = asked(ctx) else { return Vec::new() };
    let trust = match p.trust {
        PeerTrust::Trusted => "paired",
        PeerTrust::Pending => "pairing not finished",
        PeerTrust::Blocked => "blocked",
        _ => "unknown",
    };
    vec![
        k2_core::permission::card::KeyValue { key: "server".into(), value: crate::federation_routes::peer_host(&p) },
        k2_core::permission::card::KeyValue { key: "fingerprint".into(), value: p.fingerprint.clone() },
        k2_core::permission::card::KeyValue { key: "now".into(), value: trust.into() },
    ]
}

pub(crate) fn actions() -> Vec<Registered> {
    vec![Registered { spec: &UNPAIR, check: check_unpair, apply: apply_unpair }, Registered { spec: &BLOCK, check: check_block, apply: apply_block }]
}

pub(crate) fn not_cardable() -> Vec<&'static NotCardableSpec> {
    NOT_CARDABLE.iter().collect()
}

#[cfg(test)]
#[path = "federation_peer_tests.rs"]
mod tests;
