//! Workspace rename notices (0.46.19), the daemon half of
//! [`k2_core::federation::rename_notice`].
//!
//! - **Sender** — [`sweep_once`] compares every workspace's handle and
//!   display name with the names recorded last time. For a change it seals
//!   one rename envelope per paired peer that may hold a connection to that
//!   workspace ([`recipients`]) into the durable federation outbox, and the
//!   outbox drain delivers it: at once when the peer answers, else with
//!   backoff, and again whenever the peer is next seen online (an inbound
//!   message from it), for up to the outbox's 7 days. A rename never waits
//!   on any of this. [`kick`] runs a pass after every identity write
//!   ([`crate::workspace_routes::emit_identity_refresh`]); [`spawn`] runs
//!   one every minute (and at boot) for any other path that renames.
//! - **Receiver** — [`receive`], called by `handle_inbound` for a verified
//!   envelope of the rename kind: checks the notice against its envelope,
//!   then updates only this server's connection rows that point at the
//!   sending peer AND are bound to that workspace id. Refusals are audited.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use k2_core::db::schema::WorkspaceRemoteConnection;
use k2_core::federation::ingress::Ingested;
use k2_core::federation::rename_notice::{self as rn, ObserveOutcome, RenameNotice, WorkspaceNames};
use k2_core::federation::{self, outbox, roster, FederationPeer, PeerStore, PeerTrust, CAP_ROSTER};
use k2_core::log_debug;
use k2_core::workspace::handle::RosterPeerScope;

use crate::cli_response::CliResponse;
use crate::session_events::{emit, SessionEvent};

/// Hop budget on a rename envelope (the same as a message's).
const RENAME_TTL: u8 = 8;
/// The periodic pass. `K2_FED_RENAME_TICK_SECS` overrides it.
const TICK_SECS: u64 = 60;
/// The audit event name, for accepted and refused notices alike.
pub const AUDIT_EVENT: &str = "federation-rename";

fn tick_interval() -> Duration {
    let secs = std::env::var("K2_FED_RENAME_TICK_SECS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(TICK_SECS);
    Duration::from_secs(secs)
}

// ─────────────────────────────────────────────────────────────────────
// Sender
// ─────────────────────────────────────────────────────────────────────

/// Every registered workspace with a handle: id → (path, names).
fn current_names() -> Result<BTreeMap<String, (String, WorkspaceNames)>, String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let mut stmt = conn
        .prepare(
            "SELECT id, path, handle, COALESCE(name, '') FROM projects \
             WHERE handle IS NOT NULL AND TRIM(handle) != '' AND path IS NOT NULL AND TRIM(path) != ''",
        )
        .map_err(|e| format!("list workspaces: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })
        .map_err(|e| format!("list workspaces: {e}"))?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (id, path, handle, name) = row.map_err(|e| format!("list workspaces: {e}"))?;
        out.insert(
            id,
            (path, WorkspaceNames { handle: handle.trim().to_ascii_lowercase(), display_name: name.trim().to_string() }),
        );
    }
    Ok(out)
}

/// The paired peers told about a rename of `workspace_id`: every Trusted
/// peer when the workspace is on this server's roster and that peer may
/// read the roster (it can have bound a connection to it, and it can see
/// the new names anyway), plus any Trusted peer this workspace itself has a
/// connection to (its messages there carry the handle). A workspace that is
/// not listed is announced to no one else: a hidden workspace's new name
/// never leaves this server.
pub(crate) fn recipients(workspace_id: &str, path: &str, store: &PeerStore) -> Vec<FederationPeer> {
    let listed = !path.is_empty() && roster::is_visible(path);
    let outgoing: Vec<WorkspaceRemoteConnection> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        WorkspaceRemoteConnection::list_for_source(&conn, workspace_id).unwrap_or_default()
    };
    store
        .list()
        .iter()
        .filter(|p| p.trust == PeerTrust::Trusted)
        .filter(|p| {
            if listed && store.require_peer(&p.fingerprint, CAP_ROSTER).is_ok() {
                return true;
            }
            let host_matches = crate::federation_routes::peer_row_host_matcher(p);
            let scope = RosterPeerScope { fingerprint: &p.fingerprint, host_matches: &host_matches };
            outgoing.iter().any(|r| scope.owns_row(&r.host, r.peer_fingerprint.as_deref()))
        })
        .cloned()
        .collect()
}

/// What one [`sweep_once`] did.
#[derive(Debug)]
pub struct SweepReport {
    pub outcome: ObserveOutcome,
    /// `(workspace id, peer fingerprint)` for every envelope queued.
    pub queued: Vec<(String, String)>,
}

static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct Flight;
impl Flight {
    fn acquire() -> Option<Self> {
        IN_FLIGHT.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| Flight)
    }
}
impl Drop for Flight {
    fn drop(&mut self) {
        IN_FLIGHT.store(false, Ordering::SeqCst);
    }
}

/// One pass: observe the names, queue a notice per change and peer, then
/// start a drain of each peer that got one. Blocking. `None` when another
/// pass is running.
pub fn sweep_once() -> Result<Option<SweepReport>, String> {
    let Some(_flight) = Flight::acquire() else {
        return Ok(None);
    };
    let names = current_names()?;
    let current: BTreeMap<String, WorkspaceNames> =
        names.iter().map(|(id, (_, n))| (id.clone(), n.clone())).collect();
    let store = PeerStore::load()?;
    let mut key: Option<rcgen::KeyPair> = None;
    let mut queued: Vec<(String, String)> = Vec::new();
    let outcome = rn::observe(&current, |change| {
        let path = names.get(&change.workspace_id).map(|(p, _)| p.as_str()).unwrap_or("");
        let peers = recipients(&change.workspace_id, path, &store);
        log_debug!(
            "[federation/rename] {} renamed {} ({:?}) -> {} ({:?}); telling {} peer(s)",
            change.workspace_id,
            change.previous_handle,
            change.previous_display_name,
            change.handle,
            change.display_name,
            peers.len()
        );
        if peers.is_empty() {
            return Ok(());
        }
        if key.is_none() {
            key = Some(federation::identity::load_or_create()?);
        }
        let key = key.as_ref().ok_or("identity key unavailable")?;
        let signal = RenameNotice::from_change(change).signal();
        for p in peers {
            let bytes = federation::seal(&signal, key, &p.subdomain, RENAME_TTL).map_err(|e| e.to_string())?;
            outbox::enqueue(&p.fingerprint, &bytes)?;
            queued.push((change.workspace_id.clone(), p.fingerprint.clone()));
        }
        Ok(())
    })?;
    if let ObserveOutcome::Observed { failed, .. } = &outcome {
        for (c, e) in failed {
            log_debug!("[federation/rename] WARN: notice for {} not queued ({e}); retried next pass", c.workspace_id);
        }
    }
    let peers: BTreeSet<&str> = queued.iter().map(|(_, fp)| fp.as_str()).collect();
    for fp in peers {
        kick_drain(fp);
    }
    Ok(Some(SweepReport { outcome, queued }))
}

/// Tests turn the background passes on explicitly, so a test's rename
/// never dials anything.
#[cfg(test)]
pub(crate) static BACKGROUND_IN_TESTS: AtomicBool = AtomicBool::new(false);

fn background_allowed() -> bool {
    #[cfg(test)]
    if !BACKGROUND_IN_TESTS.load(Ordering::SeqCst) {
        return false;
    }
    true
}

fn kick_drain(fp: &str) {
    if background_allowed() {
        crate::federation_drain::kick(fp);
    }
}

/// Run one pass now on a background thread (after an identity write).
/// No-op while federation is off. Never blocks the caller.
pub fn kick() {
    if !background_allowed() || !federation::enabled() {
        return;
    }
    let spawned = std::thread::Builder::new().name("fed-rename".into()).spawn(|| {
        if let Err(e) = sweep_once() {
            log_debug!("[federation/rename] WARN: pass failed: {e}");
        }
    });
    if let Err(e) = spawned {
        log_debug!("[federation/rename] WARN: spawn pass thread: {e}");
    }
}

/// The periodic pass. The first one runs at once (boot): a rename made
/// while federation was off, or by a path that does not kick, goes out now.
pub fn spawn() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let tick = tick_interval();
        loop {
            if federation::enabled() {
                match tokio::task::spawn_blocking(sweep_once).await {
                    Ok(Err(e)) => log_debug!("[federation/rename] WARN: pass failed: {e}"),
                    Err(e) => log_debug!("[federation/rename] WARN: pass panicked: {e}"),
                    Ok(Ok(_)) => {}
                }
            }
            tokio::time::sleep(tick).await;
        }
    })
}

// ─────────────────────────────────────────────────────────────────────
// Receiver
// ─────────────────────────────────────────────────────────────────────

fn peer_label(store: &PeerStore, fp: &str) -> String {
    store
        .get(fp)
        .map(|p| p.label.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| fp.chars().take(16).collect())
}

fn audit(label: &str, outcome: String) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        AUDIT_EVENT,
        label,
        outcome,
        "federation",
        "-",
        "api",
    ));
}

fn refused(label: &str, fp: &str, workspace: &str, e: &rn::RenameRefusal) -> CliResponse {
    log_debug!("[federation/rename] notice from {fp} ({label}) refused: {} ({e})", e.code());
    audit(label, format!("refused:{}:{}", e.code(), federation::escape_capped(workspace, 64)));
    CliResponse {
        status: e.status(),
        content_type: "application/json",
        body: serde_json::json!({ "error": e.to_string(), "code": e.code() }).to_string(),
    }
}

/// The workspace id a notice payload claims, for the audit line only
/// (shape-checked notices have a plain id; anything else is left out).
fn claimed_workspace(ingested: &Ingested) -> String {
    match &ingested.signal.kind {
        k2_core::awareness::SignalKind::Custom { payload, .. } => payload
            .get("workspace_id")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .unwrap_or("-")
            .to_string(),
        _ => "-".to_string(),
    }
}

/// `handle_inbound`'s branch for a verified envelope of the rename kind.
/// The envelope already passed the ingress gate (signature against the
/// pinned key, Trusted + `inbound`, replay / skew / ttl) and the durable
/// seen check.
pub(crate) fn receive(store: &PeerStore, ingested: &Ingested) -> CliResponse {
    let fp = ingested.peer_fingerprint.as_str();
    let label = peer_label(store, fp);
    let notice = match rn::check_notice(&ingested.signal) {
        Ok(n) => n,
        Err(e) => return refused(&label, fp, &claimed_workspace(ingested), &e),
    };
    let Some(peer) = store.get(fp) else {
        // Ingress just checked the pin; a peer removed in between.
        return refused(&label, fp, &notice.workspace_id, &rn::RenameRefusal::NotYourWorkspace);
    };
    if !federation::seen::claim(fp, &ingested.msg_uuid) {
        return crate::federation_routes::already_received_response(&ingested.msg_uuid);
    }
    let host_matches = crate::federation_routes::peer_row_host_matcher(peer);
    let scope = RosterPeerScope { fingerprint: fp, host_matches: &host_matches };
    // Ordering: only a notice newer than the last one applied from this peer
    // for this workspace changes anything. "Is it newer", the update and the
    // record happen under one lock.
    let _versions = rn::versions_lock();
    let last = match rn::last_applied(fp, &notice.workspace_id) {
        Ok(v) => v,
        Err(e) => {
            federation::seen::forget(fp, &ingested.msg_uuid);
            return refused(&label, fp, &notice.workspace_id, &rn::RenameRefusal::Store(e));
        }
    };
    if notice.seq <= last {
        log_debug!(
            "[federation/rename] stale notice from {fp} ({label}) for {}: seq {} is not newer than {last}; ignored",
            notice.workspace_id,
            notice.seq
        );
        audit(&label, format!("stale:{}:seq={}<={last}", notice.workspace_id, notice.seq));
        // Terminal and harmless: the sender counts it delivered (a newer
        // notice already landed), nothing changes.
        return CliResponse::ok_json(
            serde_json::json!({
                "ok": true,
                "delivered": true,
                "mode": "workspace_renamed",
                "stale": true,
                "seq": notice.seq,
                "appliedSeq": last,
            })
            .to_string(),
        );
    }
    let applied = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        rn::apply_to_connections(&conn, &scope, &notice)
    };
    let applied = match applied.and_then(|a| {
        rn::record_applied(fp, &notice.workspace_id, notice.seq).map(|_| a).map_err(rn::RenameRefusal::Store)
    }) {
        Ok(a) => a,
        Err(e) => {
            // Nothing was written: the uuid is not kept as received.
            federation::seen::forget(fp, &ingested.msg_uuid);
            return refused(&label, fp, &notice.workspace_id, &e);
        }
    };
    if applied.updated > 0 {
        log_debug!(
            "[federation/rename] peer {fp} ({label}): workspace {} is now {} ({:?}); {} connection(s) updated",
            notice.workspace_id,
            notice.handle,
            notice.display_name,
            applied.updated
        );
        audit(
            &label,
            format!(
                "ok:{}:{}->{}:rows={}:seq={}",
                notice.workspace_id, notice.previous_handle, notice.handle, applied.updated, notice.seq
            ),
        );
        let _ = emit(SessionEvent::FederationPeersChanged {
            fingerprint: fp.to_string(),
            reason: "workspace_renamed".to_string(),
        });
    }
    CliResponse::ok_json(
        serde_json::json!({
            "ok": true,
            "delivered": true,
            "mode": "workspace_renamed",
            "rows": applied.rows,
            "updated": applied.updated,
            "clashes": applied.clashes,
        })
        .to_string(),
    )
}

/// For the ingress refusal path: when unverified bytes CLAIM to be a rename
/// notice, the claimed sender fingerprint (hex, first 16 characters) for
/// the audit line. `None` for anything else, so other refused traffic adds
/// nothing to the audit log.
pub(crate) fn claimed_rename_sender(body: &[u8]) -> Option<String> {
    let env: federation::FederationEnvelope = serde_json::from_slice(body).ok()?;
    if !rn::is_rename_signal(&env.payload.signal) {
        return None;
    }
    let fp: String =
        env.payload.from_fingerprint.chars().filter(|c| c.is_ascii_hexdigit()).take(16).collect();
    Some(if fp.is_empty() { "-".to_string() } else { format!("unverified:{fp}") })
}

/// Unverified refusals written as their own audit row per window: at most
/// [`UNVERIFIED_ROWS_PER_WINDOW`] in all, and one per claimed sender. The
/// claimed fingerprint is the attacker's choice, so only the total cap
/// bounds the log; the rest is counted into one summary row.
pub(crate) const UNVERIFIED_ROWS_PER_WINDOW: usize = 5;
pub(crate) const UNVERIFIED_WINDOW: Duration = Duration::from_secs(60);

/// The audit limiter for unverified rename notices (the public route).
#[derive(Debug, Default)]
pub(crate) struct UnverifiedLimiter {
    window_start: Option<std::time::Instant>,
    written: usize,
    senders: BTreeSet<String>,
    /// Suppressed this window, per claimed sender.
    suppressed: BTreeMap<String, u64>,
}

impl UnverifiedLimiter {
    /// The audit outcomes (with their `user`) to write for one unverified
    /// refusal at `now`: its own row, nothing (counted), and, first in a new
    /// window, the summary of what the last window suppressed.
    pub(crate) fn note(&mut self, now: std::time::Instant, claimed: &str, code: &str) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let expired = self.window_start.is_none_or(|t| now.duration_since(t) >= UNVERIFIED_WINDOW);
        if expired {
            let total: u64 = self.suppressed.values().sum();
            if total > 0 {
                out.push((
                    "unverified".to_string(),
                    format!(
                        "suppressed:{total} unverified rename notices from {} claimed senders in the last minute",
                        self.suppressed.len()
                    ),
                ));
            }
            *self = UnverifiedLimiter { window_start: Some(now), ..Default::default() };
        }
        if self.written < UNVERIFIED_ROWS_PER_WINDOW && self.senders.insert(claimed.to_string()) {
            self.written += 1;
            out.push((claimed.to_string(), format!("refused:{code}")));
        } else {
            *self.suppressed.entry(claimed.to_string()).or_insert(0) += 1;
        }
        out
    }
}

fn unverified_limiter() -> &'static std::sync::Mutex<UnverifiedLimiter> {
    static L: std::sync::OnceLock<std::sync::Mutex<UnverifiedLimiter>> = std::sync::OnceLock::new();
    L.get_or_init(Default::default)
}

/// Tests start each from an empty window.
#[cfg(test)]
pub(crate) fn reset_unverified_limiter() {
    *unverified_limiter().lock().unwrap_or_else(|p| p.into_inner()) = UnverifiedLimiter::default();
}

/// Audit an ingress refusal of a rename notice (forged signature, unknown
/// or untrusted sender, replay, skew), rate-limited ([`UnverifiedLimiter`]).
pub(crate) fn audit_ingress_refusal(claimed: &str, code: &str) {
    let rows = unverified_limiter()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .note(std::time::Instant::now(), claimed, code);
    for (user, outcome) in rows {
        audit(&user, outcome);
    }
}

#[cfg(test)]
#[path = "federation_rename_tests.rs"]
mod tests;
