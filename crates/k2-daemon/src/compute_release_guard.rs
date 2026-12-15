//! Is a release running right now? (prd-compute-care-0476 6a.)
//!
//! One answer for everything that must never touch the fleet during a
//! release (the reboot card today, a reboot round later). A release is
//! active when any of these holds:
//! 1. a `release` CI run (`ci release`, `ci_runs.kind`) is running;
//! 2. a queued or running compute job was submitted `--for <version>`, or
//!    is a CI-tier job on a node carrying this server's `release` label;
//! 3. a connected node refuses work for a foreign lock that is a release
//!    lock: on a `release`-labelled node, or a lock path naming a release
//!    (the release Mac's `/var/tmp/k2-release.lock`, `release-lock.sh`).
//!
//! It errs towards "active": a wrong yes only delays a card.

use rusqlite::Connection;

use k2_core::ci;
use k2_core::compute::proto::frames::Offer;
use k2_core::compute::proto::refusal::FOREIGN_LOCK;
use k2_core::compute::{server_labels, store};

use crate::compute_displace::RELEASE_LABEL;

/// A node's live state: `(connected, its last offer)`.
pub type Live<'a> = &'a dyn Fn(&str) -> (bool, Option<Offer>);

/// The live engine's view of a node.
pub fn live(node_id: &str) -> (bool, Option<Offer>) {
    let (online, _, offer) = crate::compute_ws::live_view(node_id);
    (online, offer)
}

/// Why a release is active now, in a few words, or `None`.
pub fn release_active(conn: &Connection) -> Option<String> {
    release_active_with(conn, &live)
}

pub fn release_active_with(conn: &Connection, live: Live<'_>) -> Option<String> {
    if let Some(r) = ci::running_runs(conn).into_iter().find(|r| r.kind == "release") {
        return Some(format!("release run {} is running", r.short()));
    }
    let labels = server_labels::all(conn);
    let release_node = |id: &str| labels.of(id).contains(RELEASE_LABEL);
    if let Some(why) = release_job(conn, &release_node) {
        return Some(why);
    }
    for n in store::list_nodes(conn, false).into_iter().filter(|n| n.state == "active") {
        let (online, offer) = live(&n.id);
        let Some(r) = offer.and_then(|o| o.refusal).filter(|r| online && r.code == FOREIGN_LOCK) else { continue };
        if release_node(&n.id) || r.message.contains("release") {
            return Some(format!("{} holds a release lock", n.name));
        }
    }
    None
}

/// The first queued or running job that belongs to a release.
fn release_job(conn: &Connection, release_node: &dyn Fn(&str) -> bool) -> Option<String> {
    let mut st = conn
        .prepare(
            "SELECT id, state, tier, node_id, json_extract(plan_json, '$.k2ctl.forVersion') FROM compute_jobs \
             WHERE state IN ('queued', 'assigned', 'preparing', 'running', 'finishing') ORDER BY created_at, id",
        )
        .ok()?;
    let rows = st
        .query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, Option<String>>(4)?))
        })
        .ok()?;
    for (id, state, tier, node, for_version) in rows.filter_map(Result::ok) {
        let short = &id[..id.len().min(8)];
        if let Some(v) = for_version.filter(|v| !v.is_empty()) {
            return Some(format!("job {short} for {v} is {state}"));
        }
        if tier.as_deref() == Some("ci") && node.as_deref().is_some_and(release_node) {
            return Some(format!("CI job {short} is {state} on a release node"));
        }
    }
    None
}
