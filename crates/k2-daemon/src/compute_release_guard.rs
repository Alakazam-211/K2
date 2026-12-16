//! Is a release running right now? (prd-compute-care-0476 6a.)
//!
//! One answer for everything that must never touch the fleet during a
//! release (the reboot card today, a reboot round later). A release is
//! active when any of these holds:
//! 1. a `release` CI run (`ci release`, `ci_runs.kind`) is running;
//! 2. a queued or running compute job was submitted `--for <version>`, or
//!    is a CI-tier job on a node carrying this server's `release` label;
//! 3. a connected node holds a foreign lock that is a release lock: on a
//!    `release`-labelled node, or a lock path naming a release (the
//!    release Mac's `/var/tmp/k2-release.lock`, `release-lock.sh`). A
//!    0.47.6+ node reports the held lock apart from its refusal
//!    (`host.foreign_lock`), so a paused, draining or busy release Mac
//!    still shows it; an older node shows it only as its refusal
//!    (`foreign_lock`), which a pause or a drain comes before. Any other
//!    refusal (a drain for a reboot, its owner at the keyboard) is no
//!    release;
//! 4. the server-wide hold [`HOLD_KEY`] is set (`compute_admin_settings`,
//!    any non-empty value: the value says why).
//!
//! For signal 3 the release Mac must carry the `release` label and list
//! the release lock in its node policy's `foreign_locks` (the default
//! lists none). It fails closed: a database error counts as a release.

use rusqlite::{params, Connection, OptionalExtension};

use k2_core::compute::proto::frames::Offer;
use k2_core::compute::proto::refusal::FOREIGN_LOCK;
use k2_core::compute::server_labels;

use crate::compute_displace::RELEASE_LABEL;

/// The server-wide release hold (PRD 6a signal 4). Set and cleared by
/// whoever runs a release; a command for it comes later.
pub const HOLD_KEY: &str = "compute.release.hold";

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
    check(conn, live).unwrap_or_else(|e| Some(format!("the release state couldn't be read ({e})")))
}

fn check(conn: &Connection, live: Live<'_>) -> rusqlite::Result<Option<String>> {
    let hold: Option<String> = conn.query_row("SELECT value FROM compute_admin_settings WHERE key = ?1", params![HOLD_KEY], |r| r.get(0)).optional()?;
    if let Some(why) = hold.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        return Ok(Some(format!("a release hold is set ({why})")));
    }
    let run: Option<String> = conn
        .query_row("SELECT id FROM ci_runs WHERE kind = 'release' AND state = 'running' ORDER BY created_at, rowid LIMIT 1", [], |r| r.get(0))
        .optional()?;
    if let Some(id) = run {
        return Ok(Some(format!("release run {} is running", &id[..id.len().min(8)])));
    }
    let release_nodes = release_nodes(conn)?;
    if let Some(why) = release_job(conn, &release_nodes)? {
        return Ok(Some(why));
    }
    let mut st = conn.prepare("SELECT id, name FROM compute_nodes WHERE state = 'active' ORDER BY name, id")?;
    let nodes = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, name) in nodes {
        let (online, offer) = live(&id);
        let Some(o) = offer.filter(|_| online) else { continue };
        let release_node = release_nodes.contains(&id);
        let held = o.host.as_ref().and_then(|h| h.foreign_lock.as_deref());
        let refused = o.refusal.as_ref().filter(|r| r.code == FOREIGN_LOCK).map(|r| r.message.as_str());
        if held.or(refused).is_some_and(|lock| release_node || lock.contains("release")) {
            return Ok(Some(format!("{name} holds a release lock")));
        }
    }
    Ok(None)
}

/// The nodes carrying this server's `release` label. A label row that
/// can't be read is an error (fail closed).
fn release_nodes(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let prefix = server_labels::KEY_PREFIX;
    let mut st = conn.prepare("SELECT key, value FROM compute_admin_settings WHERE substr(key, 1, ?1) = ?2")?;
    let rows = st.query_map(params![prefix.len() as i64, prefix], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (key, value) = row?;
        let labels: Vec<String> = serde_json::from_str(&value)
            .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))?;
        if labels.iter().any(|l| l == RELEASE_LABEL) {
            out.push(key[prefix.len()..].to_string());
        }
    }
    Ok(out)
}

/// The first queued or running job that belongs to a release.
fn release_job(conn: &Connection, release_nodes: &[String]) -> rusqlite::Result<Option<String>> {
    let mut st = conn.prepare(
        "SELECT id, state, tier, node_id, json_extract(plan_json, '$.k2ctl.forVersion') FROM compute_jobs \
         WHERE state IN ('queued', 'assigned', 'preparing', 'running', 'finishing') ORDER BY created_at, id",
    )?;
    let rows = st.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, Option<String>>(4)?))
    })?;
    for row in rows {
        let (id, state, tier, node, for_version) = row?;
        let short = &id[..id.len().min(8)];
        if let Some(v) = for_version.filter(|v| !v.is_empty()) {
            return Ok(Some(format!("job {short} for {v} is {state}")));
        }
        if tier.as_deref() == Some("ci") && node.as_ref().is_some_and(|n| release_nodes.contains(n)) {
            return Ok(Some(format!("CI job {short} is {state} on a release node")));
        }
    }
    Ok(None)
}
