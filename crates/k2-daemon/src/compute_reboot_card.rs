//! The reboot card (prd-compute-care-0476 6a): one card for every compute
//! node whose update needs a reboot, instead of one alert per node every
//! 6 hours, and never while a release is running.
//!
//! The headless watch ([`crate::compute_admin`], every 60 s) calls
//! [`tick`]. Each tick, under the database lock: gather the pending list
//! (this server's own nodes whose live or last offer, or this boot's
//! health, says a reboot is pending) and whether a release is active
//! ([`crate::compute_release_guard`]); decide and plan with
//! `k2_core::compute::reboot_round`; save. Then, outside the lock: take
//! down every card the plan names (a card is remembered by workspace,
//! conversation and id, so one left on an old target or an old pin still
//! comes down; a failed withdrawal is tried again next tick), and post the
//! current card to the "alerts go to" workspace's Thread (no Thread there:
//! one note instead, the way the alerts went). Then record what happened.
//! A failed post is retried with a backoff.
//!
//! A person answers it once ([`run_card`]): "I'll reboot them" (there is
//! no remote reboot yet, prd item 6b), "Remind me tomorrow", or "Not until
//! after the next release". Only the current card on the current target
//! counts, and nothing is changed while a release is active or settling.

use serde_json::{json, Value as J};

use k2_core::brand::CLI_NAME;
use k2_core::compute::proto::frames::Offer;
use k2_core::compute::proto::health::Health;
use k2_core::compute::reboot_round::{self as rr, PendingNode, Posted};
use k2_core::compute::{self, admin, server_labels, store};
use k2_core::log_debug;
use k2_core::overlay;
use rusqlite::Connection;

use crate::compute_displace::RELEASE_LABEL;
use crate::compute_release_guard::{self as guard, Live};

/// The card action ([`crate::action_cards::run`]).
pub(crate) const CARD_ACTION: &str = "compute.reboot-round";
const DEDUPE: &str = "compute-reboot-round";
const TITLE: &str = "compute nodes need a reboot";

/// Does this node need a reboot? Its offer (live, or the last one it sent)
/// says so, or its last health report does when that report is from the
/// offer's boot (a report from before a reboot is old news). With no
/// offer at all, the last health report.
fn needs_reboot(offer: Option<&Offer>, health: Option<&Health>) -> bool {
    let reported = |h: &Health| h.updates.as_ref().and_then(|u| u.reboot_required) == Some(true);
    match offer {
        Some(o) => o.host.as_ref().is_some_and(|h| h.reboot_required) || health.is_some_and(|h| h.boot_id == o.boot_id && reported(h)),
        None => health.is_some_and(reported),
    }
}

/// Every node that needs a reboot now: this server's own active nodes (a
/// node shared with this server is its owner's to reboot).
pub fn pending_with(conn: &Connection, live: Live<'_>) -> Vec<PendingNode> {
    let labels = server_labels::all(conn);
    store::list_nodes(conn, false)
        .into_iter()
        .filter(|n| n.state == "active" && !n.is_tenant())
        .filter_map(|n| {
            let (online, live_offer) = live(&n.id);
            let offer = if online { live_offer } else { n.last_offer.clone() };
            let health = admin::health(conn, &n.id).map(|(_, h)| h);
            needs_reboot(offer.as_ref(), health.as_ref()).then(|| PendingNode {
                release: labels.of(&n.id).contains(RELEASE_LABEL),
                id: n.id,
                name: n.name,
                online,
            })
        })
        .collect()
}

/// One watch tick (headless).
pub fn tick(now: i64) {
    tick_with(now, &guard::live)
}

pub(crate) fn tick_with(now: i64, live: Live<'_>) {
    let (plan, nodes) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = rr::load(&conn);
        let before = st.clone();
        let pending = pending_with(&conn, live);
        let release = guard::release_active_with(&conn, live);
        let d = rr::decide(&mut st, pending, release, now);
        let target = admin::setting(&conn, admin::ALERTS_TO);
        let plan = rr::plan(&mut st, d.cards_down(), target.as_deref(), now);
        if st != before {
            // Nothing goes out unless the ask is saved first: a failed save
            // never turns into a post every minute.
            if let Err(e) = rr::save(&conn, &st, now) {
                log_debug!("[compute] reboot card state not saved: {e}");
                return;
            }
        }
        let nodes: Vec<PendingNode> = st.pending.iter().filter(|n| st.raised.contains(&n.id)).cloned().collect();
        (plan, nodes)
    };
    let gone: Vec<(Posted, Gone)> = plan.withdraw.iter().filter_map(|p| withdraw(p).map(|g| (p.clone(), g))).collect();
    let sent = plan.post.as_ref().map(|(ws, generation, alert)| deliver(ws, *generation, *alert, &nodes).map(|d| (d, *alert)));
    if gone.is_empty() && sent.is_none() {
        return;
    }
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = rr::load(&conn);
    for (p, how) in &gone {
        rr::withdrawn(&mut st, p);
        if *how == Gone::Withdrawn {
            store::record_event(&conn, "controller", "reboot_card_withdrawn", None, Some(&p.project), None, json!({"generation": p.generation}));
        }
    }
    match sent {
        Some(Ok((Delivered { posted: p, sent }, alert))) => {
            // Audited (and the hook told) only for what went out: a quiet
            // refresh with no Thread sends nothing.
            if let Some(kind) = sent {
                let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
                store::record_event(&conn, "controller", "reboot_card", None, Some(&p.project), None, json!({"nodes": names, "generation": p.generation, "as": kind, "alert": alert}));
                if alert {
                    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "reboot_card", "text": rr::prompt(&nodes, CLI_NAME)}));
                }
            }
            rr::delivered(&mut st, p);
        }
        Some(Err(e)) => {
            log_debug!("[compute] reboot card not delivered: {e}");
            rr::failed(&mut st, now);
        }
        None => {}
    }
    if let Err(e) = rr::save(&conn, &st, now) {
        log_debug!("[compute] reboot card state not saved: {e}");
    }
}

fn action(generation: u64, project: &str, nodes: &[PendingNode]) -> overlay::CardAction {
    overlay::CardAction {
        id: CARD_ACTION.to_string(),
        params: json!({"generation": generation, "project": project, "nodes": nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>()}),
        dedupe: DEDUPE.to_string(),
        result: None,
        view: None,
    }
}

/// What a delivery did: the record kept, and what went out (`card`,
/// `note`, or nothing).
struct Delivered {
    posted: Posted,
    sent: Option<&'static str>,
}

/// How a card came down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gone {
    /// Taken down now.
    Withdrawn,
    /// Already closed (answered, expired or replaced), or nothing to take down.
    Closed,
}

/// Post the card for `generation` on `ws`'s pinned Thread (an alert
/// pushes; a refresh after a node left doesn't). No Thread: an alert goes
/// as a note (it can't be withdrawn), a refresh as nothing.
fn deliver(ws: &str, generation: u64, alert: bool, nodes: &[PendingNode]) -> Result<Delivered, String> {
    let prompt = rr::prompt(nodes, CLI_NAME);
    #[cfg(test)]
    {
        test_seams::post_fails()?;
    }
    let Some(conv) = crate::overlay_routes::pinned_chat_of(ws) else {
        let posted = Posted { generation, project: ws.to_string(), conversation: None, card: None };
        if !alert {
            return Ok(Delivered { posted, sent: None });
        }
        crate::compute_admin::deliver_note(Some(ws), None, TITLE, &format!("[{CLI_NAME} compute alert] {prompt}"));
        return Ok(Delivered { posted, sent: Some("note") });
    };
    let audience = if alert { crate::overlay_routes::CardAudience::AgentPost } else { crate::overlay_routes::CardAudience::Logins(Vec::new()) };
    match crate::overlay_routes::present_action_card(
        Some(&conv),
        ws,
        &prompt,
        &rr::answer::ALL,
        action(generation, ws, nodes),
        true,
        overlay::now_secs() + overlay::DEFAULT_CARD_EXPIRY_SECS,
        audience,
    )? {
        crate::overlay_routes::Presented::Card { id, .. } => {
            Ok(Delivered { posted: Posted { generation, project: ws.to_string(), conversation: Some(conv), card: Some(id) }, sent: Some("card") })
        }
        other => Err(format!("the card wasn't posted: {other:?}")),
    }
}

/// Take a card down. `Some` once it is gone; `None` to try again.
fn withdraw(p: &Posted) -> Option<Gone> {
    let (Some(conv), Some(card)) = (p.conversation.as_deref(), p.card.as_deref()) else { return Some(Gone::Closed) };
    #[cfg(test)]
    if test_seams::void_fails() {
        return None;
    }
    match overlay::pending_action_cards(conv, CARD_ACTION, DEDUPE, overlay::now_secs()) {
        Ok(waiting) if !waiting.iter().any(|w| w == card) => Some(Gone::Closed),
        Ok(_) => match overlay::void_card(conv, &p.project, card, None) {
            Ok(cb) => {
                crate::overlay_routes::publish_action_frame(&cb);
                Some(Gone::Withdrawn)
            }
            Err(e) => {
                log_debug!("[compute] reboot card {card}: withdraw: {e}");
                None
            }
        },
        Err(e) => {
            log_debug!("[compute] reboot card {card}: waiting cards: {e}");
            None
        }
    }
}

/// A person's answer (the answer route already checked it is a person and
/// one of the card's options).
pub(crate) fn run_card(params: &J, answer: &str, by: &str) -> Result<J, String> {
    run_card_with(params, answer, by, clock(), &guard::live)
}

/// The answer's clock (tests move it with the watch's).
fn clock() -> i64 {
    #[cfg(test)]
    if let Some(t) = test_seams::now() {
        return t;
    }
    compute::now()
}

pub(crate) fn run_card_with(params: &J, answer: &str, by: &str, now: i64, live: Live<'_>) -> Result<J, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut st = rr::load(&conn);
    let generation = params.get("generation").and_then(J::as_u64).unwrap_or(0);
    let project = params.get("project").and_then(J::as_str).unwrap_or("");
    let target = admin::setting(&conn, admin::ALERTS_TO);
    rr::check_card(&st, generation, project, target.as_deref())?;
    if let Some(why) = guard::release_active_with(&conn, live) {
        rr::note_release(&mut st, why.clone(), now);
        rr::save(&conn, &st, now)?;
        return Err(format!("A release is running ({why}), so nothing was changed. You'll be asked again after it."));
    }
    if let Some(why) = rr::settling(&st, now) {
        return Err(format!("A release only just ended ({why}), so nothing was changed. You'll be asked again in a few minutes."));
    }
    // The card answers for the nodes it named: if the live list changed
    // since (one rebooted, another joined), nothing changes and the next
    // tick sends a card for the list as it is.
    let pending = pending_with(&conn, live);
    let mut ids: Vec<&str> = pending.iter().map(|n| n.id.as_str()).collect();
    ids.sort_unstable();
    if ids.is_empty() || ids != st.raised.iter().map(String::as_str).collect::<Vec<_>>() {
        return Err("The nodes that need a reboot changed since this card was sent, so nothing was changed. A new card follows if any still need one.".into());
    }
    rr::apply_answer(&mut st, answer, now)?;
    rr::save(&conn, &st, now)?;
    store::record_event(&conn, by, "reboot_card_answer", None, Some(project), None, json!({"answer": answer, "generation": generation}));
    let message = match answer {
        rr::answer::ACK if pending.is_empty() => "No node needs a reboot any more.".to_string(),
        rr::answer::ACK => format!("Noted. Reboot one at a time, as the card says: {}.", rr::names(&pending)),
        rr::answer::DEFER => "You'll be asked again tomorrow.".to_string(),
        _ => "You'll be asked again after the next release.".to_string(),
    };
    Ok(json!({"message": message, "nodes": pending.iter().map(|n| n.name.as_str()).collect::<Vec<_>>()}))
}

/// Test seams: the next N posts or withdrawals fail; the answer's clock.
#[cfg(test)]
pub(crate) mod test_seams {
    use std::cell::Cell;

    thread_local! {
        static FAIL_POSTS: Cell<u32> = const { Cell::new(0) };
        static FAIL_VOIDS: Cell<u32> = const { Cell::new(0) };
    }

    thread_local! {
        static NOW: Cell<Option<i64>> = const { Cell::new(None) };
    }

    /// The clock an answer on the route reads.
    pub fn set_now(t: Option<i64>) {
        NOW.with(|c| c.set(t));
    }

    pub(super) fn now() -> Option<i64> {
        NOW.with(Cell::get)
    }

    pub fn fail_posts(n: u32) {
        FAIL_POSTS.with(|c| c.set(n));
    }

    pub fn fail_voids(n: u32) {
        FAIL_VOIDS.with(|c| c.set(n));
    }

    fn take(c: &'static std::thread::LocalKey<Cell<u32>>) -> bool {
        c.with(|v| {
            let n = v.get();
            if n > 0 {
                v.set(n - 1);
            }
            n > 0
        })
    }

    pub(super) fn post_fails() -> Result<(), String> {
        if take(&FAIL_POSTS) {
            return Err("injected post failure".into());
        }
        Ok(())
    }

    pub(super) fn void_fails() -> bool {
        take(&FAIL_VOIDS)
    }
}

#[cfg(test)]
#[path = "compute_reboot_card_tests.rs"]
mod tests;
