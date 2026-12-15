//! The reboot card (prd-compute-care-0476 6a): one card for every compute
//! node whose update needs a reboot, instead of one alert per node every
//! 6 hours, and never while a release is running.
//!
//! The headless watch ([`crate::compute_admin`], every 60 s) calls
//! [`tick`]: it gathers the pending list (this server's own nodes whose
//! live offer or last health says a reboot is pending) and whether a
//! release is active ([`crate::compute_release_guard`]); the rules are
//! `k2_core::compute::reboot_round`. The card goes to the "alerts go to"
//! workspace's Thread (no Thread there: one note instead, the way the
//! alerts went), one waiting at a time; a newer list replaces it. A
//! release starting takes a waiting card down, and so does an empty list.
//!
//! A person answers it once ([`run_card`]): "I'll reboot them" (there is
//! no remote reboot yet, prd item 6b), "Remind me tomorrow", or "Not until
//! after the next release". "I'll reboot them" is refused while a release
//! is active.

use serde_json::{json, Value as J};

use k2_core::brand::CLI_NAME;
use k2_core::compute::reboot_round::{self as rr, PendingNode};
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

/// Does this node need a reboot? Its live offer says so, or its last
/// health report does (one from this boot when it is connected: a report
/// from before a reboot is old news).
fn needs_reboot(online: bool, offer: Option<&compute::proto::frames::Offer>, health: Option<&compute::proto::health::Health>) -> bool {
    let reported = |h: &compute::proto::health::Health| h.updates.as_ref().and_then(|u| u.reboot_required) == Some(true);
    match offer.filter(|_| online) {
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
            let (online, offer) = live(&n.id);
            let health = admin::health(conn, &n.id).map(|(_, h)| h);
            needs_reboot(online, offer.as_ref(), health.as_ref()).then(|| PendingNode {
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
    let (decision, to) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let mut st = rr::load(&conn);
        let before = st.clone();
        let pending = pending_with(&conn, live);
        let release = guard::release_active_with(&conn, live);
        let d = rr::decide(&mut st, pending, release, now);
        if st != before {
            if let Err(e) = rr::save(&conn, &st, now) {
                log_debug!("[compute] reboot card state not saved: {e}");
            }
        }
        let to = admin::setting(&conn, admin::ALERTS_TO);
        match &d {
            rr::Decision::Ask(nodes) => {
                let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
                store::record_event(&conn, "controller", "reboot_card", None, to.as_deref(), None, json!({"nodes": names}));
            }
            rr::Decision::Held { reason, take_down: true } => {
                store::record_event(&conn, "controller", "reboot_card_held", None, to.as_deref(), None, json!({"release": reason}));
            }
            _ => {}
        }
        (d, to)
    };
    match decision {
        rr::Decision::Ask(nodes) => present(to.as_deref(), &nodes, now),
        rr::Decision::Held { take_down: true, .. } | rr::Decision::Clear { take_down: true } => {
            take_down(to.as_deref(), now);
        }
        _ => {}
    }
}

fn action(nodes: &[PendingNode]) -> overlay::CardAction {
    overlay::CardAction {
        id: CARD_ACTION.to_string(),
        params: json!({"nodes": nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>()}),
        dedupe: DEDUPE.to_string(),
        result: None,
        view: None,
    }
}

/// Post the card (replacing one that waits). No "alerts go to" workspace:
/// nothing is delivered, as with the alerts.
fn present(to: Option<&str>, nodes: &[PendingNode], now: i64) {
    let prompt = rr::prompt(nodes, CLI_NAME);
    k2_core::agent_hooks::emit(k2_core::agent_hooks::HookEvent::SyncSettings, json!({"compute": "reboot_card", "text": prompt}));
    let Some(ws) = to else { return };
    #[cfg(test)]
    {
        let _ = now;
        test_seams::record_card(ws, &prompt, &action(nodes).params);
    }
    #[cfg(not(test))]
    match crate::overlay_routes::present_action_card(
        None,
        ws,
        &prompt,
        &rr::answer::ALL,
        action(nodes),
        true,
        now + overlay::DEFAULT_CARD_EXPIRY_SECS,
        crate::overlay_routes::CardAudience::AgentPost,
    ) {
        Ok(crate::overlay_routes::Presented::NoThread) => {
            crate::compute_admin::deliver_note(Some(ws), None, TITLE, &format!("[{CLI_NAME} compute alert] {prompt}"))
        }
        Ok(_) => {}
        Err(e) => log_debug!("[compute] reboot card on {ws}: {e}"),
    }
}

/// Take down a waiting card. Returns how many came down.
fn take_down(to: Option<&str>, now: i64) -> usize {
    let Some(ws) = to else { return 0 };
    #[cfg(test)]
    {
        let _ = now;
        test_seams::record_take_down(ws);
        0
    }
    #[cfg(not(test))]
    {
        let Some(conv) = crate::overlay_routes::pinned_chat_of(ws) else { return 0 };
        let waiting = match overlay::pending_action_cards(&conv, CARD_ACTION, DEDUPE, now) {
            Ok(w) => w,
            Err(e) => {
                log_debug!("[compute] reboot card: waiting cards on {conv}: {e}");
                return 0;
            }
        };
        let mut n = 0;
        for id in waiting {
            match overlay::void_card(&conv, ws, &id, None) {
                Ok(cb) => {
                    crate::overlay_routes::publish_action_frame(&cb);
                    n += 1;
                }
                Err(e) => log_debug!("[compute] reboot card: take down {id}: {e}"),
            }
        }
        n
    }
}

/// A person's answer (the answer route already checked it is a person and
/// one of the card's options).
pub(crate) fn run_card(answer: &str, by: &str) -> Result<J, String> {
    run_card_with(answer, by, compute::now(), &guard::live)
}

pub(crate) fn run_card_with(answer: &str, by: &str, now: i64, live: Live<'_>) -> Result<J, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if answer == rr::answer::ACK {
        if let Some(why) = guard::release_active_with(&conn, live) {
            return Err(format!("A release is running ({why}): reboot nothing until it ends. You'll be asked again after it."));
        }
    }
    let mut st = rr::load(&conn);
    rr::apply_answer(&mut st, answer, now)?;
    rr::save(&conn, &st, now)?;
    store::record_event(&conn, by, "reboot_card_answer", None, None, None, json!({"answer": answer}));
    let message = match answer {
        rr::answer::ACK if st.pending.is_empty() => "No node needs a reboot any more.".to_string(),
        rr::answer::ACK => format!("Noted. Reboot one at a time: {}.", rr::names(&st.pending)),
        rr::answer::DEFER => "You'll be asked again tomorrow.".to_string(),
        _ => "You'll be asked again after the next release.".to_string(),
    };
    Ok(json!({"message": message, "nodes": st.pending.iter().map(|n| n.name.as_str()).collect::<Vec<_>>()}))
}

#[cfg(test)]
pub(crate) mod test_seams {
    use std::sync::Mutex;

    /// `(workspace, prompt, the card action's params)`.
    static CARDS: Mutex<Vec<(String, String, serde_json::Value)>> = Mutex::new(Vec::new());
    static TAKE_DOWNS: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub(super) fn record_card(ws: &str, prompt: &str, params: &serde_json::Value) {
        CARDS.lock().unwrap().push((ws.to_string(), prompt.to_string(), params.clone()));
    }

    pub(super) fn record_take_down(ws: &str) {
        TAKE_DOWNS.lock().unwrap().push(ws.to_string());
    }

    /// Cards posted to `ws`, `(prompt, params)` (taken).
    pub fn take_cards(ws: &str) -> Vec<(String, serde_json::Value)> {
        let mut g = CARDS.lock().unwrap();
        let (mine, rest): (Vec<_>, Vec<_>) = g.drain(..).partition(|(w, _, _)| w == ws);
        *g = rest;
        mine.into_iter().map(|(_, p, v)| (p, v)).collect()
    }

    /// How many take-downs `ws` saw (taken).
    pub fn take_take_downs(ws: &str) -> usize {
        let mut g = TAKE_DOWNS.lock().unwrap();
        let n = g.iter().filter(|w| *w == ws).count();
        g.retain(|w| w != ws);
        n
    }
}

#[cfg(test)]
#[path = "compute_reboot_card_tests.rs"]
mod tests;
