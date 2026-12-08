//! Unpair, block and unblock a paired server (0.47.2, Kessel Steward
//! 12-07): `k2 connections unpair|block|unblock <server>`.
//!
//! Routes (POST only; the owner token, an Owner or an Admin login):
//! - `POST /cli/federation/peers/unpair  {peer}`: forget the pairing. The
//!   two owners can pair again later.
//! - `POST /cli/federation/peers/block   {peer}`: refuse that server until
//!   someone unblocks it, even if it pairs again.
//! - `POST /cli/federation/peers/unblock {peer}`: lift the block (the trust
//!   it had before comes back).
//!
//! `peer` is the server's host, label, subdomain, fingerprint or a
//! fingerprint prefix of at least 8 characters; two matches are refused
//! with the candidates. The routes answer whether "Connect agents across
//! servers" is on or off, so a server can be blocked before federation is
//! turned back on.
//!
//! An agent is refused `owner_only` with the peer it named, so with its
//! permission cards on the refusal ends with `Ask with: k2 permission
//! request federation.peer-unpair|federation.peer-block peer=<server>`
//! (`permission::actions::federation_peer`). Unblock gives a server back
//! its trust without a pairing, so it has no card (the owner-card sweep's
//! "trust roots" row): a person does it.
//!
//! What happens at once on unpair and block:
//! - the store change (`k2_core::federation::revoke`), with the epoch bumped;
//! - every message still queued to that server is dead-lettered here with
//!   a reason that says so (`refused_here: …`), never dialed again;
//! - a pairing with it that is half done is dropped;
//! - work with it already in flight is cut: an inbound message that passed
//!   the gate before the change is refused before it is delivered
//!   ([`inbound_cut`]), a send's next try is not made
//!   ([`send_cut`]) and the outbox drain stops dialing it
//!   ([`drain_dial`], [`refuse_drain`]);
//! - its next request is refused: an unknown or untrusted server at the
//!   ingress gate (`federation_routes::ingress_reject`, with a `code`);
//! - one Access Audit line (`federation-peer-unpair` / `-block` /
//!   `-unblock`): who, the server, how many queued messages were refused,
//!   and `askedBy=… via=permission-card` when a card ran it;
//! - `federation_peers_changed` on the session bus, so open clients refetch.
//!
//! Where this touches the federation outbox: only [`refuse_queued`] (each
//! queued item goes through `outbox::dead_letter`) and the one-line wrapper
//! in `federation_drain::drain_peer`. `drain_peer_with` is unchanged.

use k2_core::federation::{self, outbox, revoke, FederationPeer, PeerStore, PeerTrust};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use k2_core::brand::CLI_NAME;

pub(crate) const UNPAIR_ROUTE: &str = "/cli/federation/peers/unpair";
pub(crate) const BLOCK_ROUTE: &str = "/cli/federation/peers/block";
pub(crate) const UNBLOCK_ROUTE: &str = "/cli/federation/peers/unblock";

/// The shortest fingerprint prefix a selector may be.
const MIN_FP_PREFIX: usize = 8;

/// The three changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verb {
    Unpair,
    Block,
    Unblock,
}

impl Verb {
    pub(crate) fn of_route(path: &str) -> Option<Verb> {
        match path {
            UNPAIR_ROUTE => Some(Verb::Unpair),
            BLOCK_ROUTE => Some(Verb::Block),
            UNBLOCK_ROUTE => Some(Verb::Unblock),
            _ => None,
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Verb::Unpair => "unpair",
            Verb::Block => "block",
            Verb::Unblock => "unblock",
        }
    }

    /// The Access Audit event.
    pub(crate) fn audit_event(self) -> &'static str {
        match self {
            Verb::Unpair => "federation-peer-unpair",
            Verb::Block => "federation-peer-block",
            Verb::Unblock => "federation-peer-unblock",
        }
    }
}

/// A refusal: status, code and the hint the CLI prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub status: &'static str,
    pub code: &'static str,
    pub hint: String,
}

impl Refusal {
    fn new(status: &'static str, code: &'static str, hint: impl Into<String>) -> Self {
        Self { status, code, hint: hint.into() }
    }

    pub(crate) fn response(&self) -> CliResponse {
        CliResponse {
            status: self.status,
            content_type: "application/json",
            body: json!({ "ok": false, "error": { "code": self.code, "hint": self.hint } }).to_string(),
        }
    }
}

/// The route, after the dispatcher's POST guard. `actor` is the owner or
/// admin identity (`owner-token` / `user:<name>`), `None` for anyone else
/// (an agent passport, a Member login), who is refused `owner_only` with
/// the peer they named, so the walls map can teach the card.
pub(crate) fn handle(verb: Verb, actor: Option<&str>, body: &[u8]) -> CliResponse {
    let v: Value = match serde_json::from_slice(body) {
        Ok(v) => v,
        Err(e) => return Refusal::new("400 Bad Request", "bad_body", format!("the body is JSON with peer: {e}")).response(),
    };
    let peer = v.get("peer").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let Some(actor) = actor else {
        return owner_only(verb).response();
    };
    if peer.is_empty() {
        return Refusal::new(
            "400 Bad Request",
            "bad_args",
            format!("name the server: {CLI_NAME} connections {} <host|label|fingerprint> ({CLI_NAME} fed peers lists them)", verb.word()),
        )
        .response();
    }
    match run_as(verb, actor, None, peer, None) {
        Ok(v) => CliResponse::ok_json(v.to_string()),
        Err(r) => r.response(),
    }
}

/// The refusal for everyone but the owner and admins. The card's value
/// is read from the request's own `peer` (the walls map).
fn owner_only(verb: Verb) -> Refusal {
    let what = match verb {
        Verb::Unpair => "unpair a paired server",
        Verb::Block => "block a paired server",
        Verb::Unblock => "unblock a server",
    };
    Refusal::new("403 Forbidden", "owner_only", format!("only this server's owner or an admin can {what}"))
}

/// The pinned peers a selector names.
fn matching<'a>(store: &'a PeerStore, sel: &str) -> Vec<&'a FederationPeer> {
    let low = sel.to_ascii_lowercase();
    store
        .list()
        .iter()
        .filter(|p| {
            crate::federation_routes::peer_selector_matches(p, sel)
                || crate::federation_routes::peer_host(p).eq_ignore_ascii_case(sel)
                || (!p.label.is_empty() && p.label.eq_ignore_ascii_case(sel))
                || (low.len() >= MIN_FP_PREFIX && low.bytes().all(|b| b.is_ascii_hexdigit()) && p.fingerprint.starts_with(&low))
        })
        .collect()
}

/// The one peer `sel` names, or why not.
pub(crate) fn resolve(store: &PeerStore, sel: &str) -> Result<FederationPeer, Refusal> {
    let hits = matching(store, sel);
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(Refusal::new(
            "404 Not Found",
            "peer_not_found",
            format!("no paired server matches '{sel}' (it may be unpaired already); {CLI_NAME} fed peers lists them"),
        )),
        many => {
            let names: Vec<String> = many
                .iter()
                .map(|p| format!("{} ({}…)", crate::federation_routes::peer_host(p), &p.fingerprint[..p.fingerprint.len().min(16)]))
                .collect();
            Err(Refusal::new(
                "409 Conflict",
                "peer_ambiguous",
                format!("'{sel}' matches {} paired servers: {}; name one by its fingerprint", many.len(), names.join(", ")),
            ))
        }
    }
}

/// Run `verb` on the peer `sel` names as `actor`; `asked_by` when a card
/// ran it. `pinned_fp` (a card's) must still be the peer it names.
pub(crate) fn run_as(verb: Verb, actor: &str, asked_by: Option<&str>, sel: &str, pinned_fp: Option<&str>) -> Result<Value, Refusal> {
    let store = PeerStore::load().map_err(|e| Refusal::new("500 Internal Server Error", "peer_store", format!("load peer store: {e}")))?;
    let peer = resolve(&store, sel)?;
    if let Some(fp) = pinned_fp {
        if fp != peer.fingerprint {
            return Err(Refusal::new(
                "409 Conflict",
                "stale",
                format!("'{sel}' names a different server than when this was asked (its key changed); ask again"),
            ));
        }
    }
    let fp = peer.fingerprint.clone();
    let host = crate::federation_routes::peer_host(&peer);
    let now = chrono::Utc::now();
    let by = match asked_by {
        Some(a) => format!("{actor} (asked by {a})"),
        None => actor.to_string(),
    };
    let tx = PeerStore::transact(|s| match verb {
        Verb::Block => revoke::block(s, &fp, &by, now).map(|changed| (changed, changed)),
        Verb::Unpair => revoke::unpair(s, &fp).map(|_| (true, true)),
        Verb::Unblock => revoke::unblock(s, &fp).map(|_| (true, true)),
    });
    let changed = match tx {
        Err(e) => return Err(Refusal::new("500 Internal Server Error", "peer_store", format!("peer store: {e}"))),
        Ok(Err(e)) => {
            let hint = match e {
                revoke::RevokeError::Blocked => format!(
                    "{host} is blocked; unpairing it would lift the block. Keep it blocked, or unblock it first ({CLI_NAME} connections unblock {host})"
                ),
                revoke::RevokeError::NotBlocked => format!("{host} is not blocked"),
                revoke::RevokeError::UnknownPeer => format!("{host} is not paired any more"),
            };
            let status = if e == revoke::RevokeError::UnknownPeer { "404 Not Found" } else { "409 Conflict" };
            return Err(Refusal::new(status, e.code(), hint));
        }
        Ok(Ok(changed)) => changed,
    };

    // A drain of that server that is running now refuses the rest itself
    // as it stops (`federation_drain::drain_peer`), so the message on the
    // wire is never also recorded as refused.
    let drain_running = crate::federation_drain::draining(&fp);
    let (refused, pairings, handoffs) = if verb == Verb::Unblock || !changed {
        (0, 0, 0)
    } else {
        let why = match verb {
            Verb::Unpair => format!("refused_here: {host} was unpaired by {by}"),
            _ => format!("refused_here: {host} was blocked by {by}"),
        };
        if verb == Verb::Unpair {
            unpaired().lock().unwrap_or_else(|p| p.into_inner()).insert(fp.clone());
        }
        let n = if drain_running { 0 } else { refuse_queued(&fp, &why) };
        let p = federation::pairing_v2::forget_peer(&fp);
        crate::federation_retry::set_peer_dedupes(&fp, false);
        // Secret handoffs with it still waiting end now (Steward, 0.47.2).
        let reason = if verb == Verb::Unpair { "peer_unpaired" } else { "peer_blocked" };
        let h = crate::federation_vault::cancel_for_peer(&fp, reason, &by);
        (n, p, h)
    };
    let trust_now = PeerStore::load().ok().and_then(|s| s.get(&fp).map(|p| p.trust));

    if changed {
        let mut outcome = format!("ok peer={host} fp={} queuedRefused={refused} handoffsCancelled={handoffs}", &fp[..fp.len().min(16)]);
        if let Some(a) = asked_by {
            outcome.push_str(&format!(" askedBy={a} via=permission-card"));
        }
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(verb.audit_event(), actor, outcome, "-", "-", "cli"));
        let _ = crate::session_events::emit(crate::session_events::SessionEvent::FederationPeersChanged {
            fingerprint: fp.clone(),
            reason: match verb {
                Verb::Unpair => "unpaired",
                Verb::Block => "blocked",
                Verb::Unblock => "unblocked",
            }
            .to_string(),
        });
    }
    let queued = if drain_running {
        "A delivery to it was running: it stops now and refuses the messages still queued.".to_string()
    } else {
        format!("{refused} queued message(s) to it were refused.")
    };
    let queued = if handoffs > 0 {
        format!("{queued} {handoffs} secret handoff(s) with it still waiting were cancelled.")
    } else {
        queued
    };
    // Steward 0.47.2 (SHOULD, not built): compute shares are their own.
    let queued = format!("{queued} Compute shares with that server keep running until you remove them.");
    let message = match (verb, changed) {
        (Verb::Block, false) => format!("{host} was blocked already"),
        (Verb::Block, true) => format!("Blocked {host}: it is refused until someone unblocks it, even if it pairs again. {queued}"),
        (Verb::Unpair, _) => {
            format!("Unpaired {host}: this server no longer takes its requests; the two owners can pair again later. {queued}")
        }
        (Verb::Unblock, _) => match trust_now {
            Some(PeerTrust::Trusted) => format!("Unblocked {host}: it is paired again, as before the block."),
            _ => format!("Unblocked {host}: it is not trusted yet; pair again to use it."),
        },
    };
    Ok(json!({
        "ok": true,
        "action": verb.word(),
        "changed": changed,
        "peer": { "fingerprint": fp, "host": host, "label": peer.label },
        "trust": trust_now.map(|t| serde_json::to_value(t).unwrap_or(Value::Null)).unwrap_or(json!("unpaired")),
        "queuedRefused": refused,
        "drainRunning": drain_running,
        "pairingsEnded": pairings,
        "handoffsCancelled": handoffs,
        "message": message,
    }))
}

/// Dead-letter every message still queued to `fp` with `why`. Returns how
/// many.
pub(crate) fn refuse_queued(fp: &str, why: &str) -> usize {
    let mut n = 0;
    for item in outbox::list_for_peer_ordered(fp) {
        match outbox::dead_letter(&item, why) {
            Ok(_) => n += 1,
            Err(e) => k2_core::log_debug!("[federation] refuse queued {} for {fp}: {e}", item.msg_uuid),
        }
    }
    n
}

/// The servers this daemon unpaired since it started ([`send_cut`]).
fn unpaired() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static SET: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    SET.get_or_init(Default::default)
}

fn unpaired_here(fp: &str) -> bool {
    unpaired().lock().unwrap_or_else(|p| p.into_inner()).contains(fp)
}

/// Why `fp` may not be dealt with now, when the store says it is blocked
/// or not paired: `peer_blocked` / `peer_not_paired`. `None` for a
/// trusted peer, a pending one (pairing in progress) and a store that
/// can't be read (each caller's own gate already decided those).
pub(crate) fn cut_reason(fp: &str) -> Option<&'static str> {
    let store = PeerStore::load().ok()?;
    match store.get(fp) {
        None => Some("peer_not_paired"),
        Some(p) if p.trust == PeerTrust::Blocked => Some("peer_blocked"),
        Some(_) => None,
    }
}

/// An inbound request from `fp` that passed the ingress gate before an
/// unpair or block finished: refused before anything is delivered.
pub(crate) fn inbound_cut(fp: &str) -> Option<CliResponse> {
    let code = cut_reason(fp)?;
    k2_core::log_debug!("[federation] inbound from {fp} cut: {code}");
    Some(CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        body: json!({
            "error": "this server no longer accepts requests from yours",
            "code": code,
        })
        .to_string(),
    })
}

/// A send's next try to `fp` after an unpair or block: the line that ends
/// the run.
pub(crate) fn send_cut(fp: &str) -> Option<String> {
    // A send dials a server it found paired; one missing from the store now
    // was unpaired here while it ran. A dial to a key this server never
    // pinned (a test's stub) is not this cut's business.
    if cut_reason(fp) == Some("peer_not_paired") && !unpaired_here(fp) {
        return None;
    }
    cut_reason(fp).map(|code| format!("refused here: {code} (the server was unpaired or blocked while sending)"))
}

/// The drain's dial for `fp`: refused as a transport failure (the item
/// stays queued, and [`refuse_drain`] dead-letters it right after) once
/// the peer is blocked or unpaired.
pub(crate) fn drain_dial(fp: &str, base: &str, bytes: &[u8]) -> Result<(u16, String), String> {
    drain_dial_with(fp, base, bytes, crate::federation_drain::post_inbound_status)
}

/// [`drain_dial`] with the dial given (tests).
pub(crate) fn drain_dial_with(
    fp: &str,
    base: &str,
    bytes: &[u8],
    post: impl FnOnce(&str, &[u8]) -> Result<(u16, String), String>,
) -> Result<(u16, String), String> {
    if let Some(code) = cut_reason(fp) {
        return Err(format!("refused here: {code}"));
    }
    post(base, bytes)
}

/// Before and after a drain of `fp`: when it is blocked or unpaired, its
/// queued messages are dead-lettered and the drain reports that.
pub(crate) fn refuse_drain(fp: &str) -> Option<crate::federation_drain::DrainOutcome> {
    if crate::federation_drain::draining(fp) {
        return None;
    }
    let code = cut_reason(fp)?;
    if outbox::list_for_peer_ordered(fp).is_empty() {
        return None;
    }
    let n = refuse_queued(fp, &format!("refused_here: {code}"));
    Some(crate::federation_drain::DrainOutcome::Drained { delivered: 0, dead_lettered: n })
}

/// A send to a blocked peer (`federation_routes::handle_send_until`).
pub(crate) fn blocked_send_refusal(peer: &FederationPeer) -> CliResponse {
    let host = crate::federation_routes::peer_host(peer);
    let when = peer.block.as_ref().map(|b| format!(" on {}", b.at.format("%Y-%m-%d"))).unwrap_or_default();
    Refusal::new(
        "403 Forbidden",
        "peer_blocked",
        format!(
            "{host} is blocked on this server{when}: nothing is sent to it or taken from it until the owner or an admin unblocks it ({CLI_NAME} connections unblock {host})"
        ),
    )
    .response()
}

#[cfg(test)]
#[path = "federation_peer_revoke_tests.rs"]
mod tests;
