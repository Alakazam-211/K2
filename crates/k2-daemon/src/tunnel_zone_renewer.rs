//! The zone certificates' renewer (multi-zone A3 and A3b): the daemon asks
//! the cert broker for each zone's certificate, renews it, and stops serving
//! a released name at once.
//!
//! Daemon-driven only; the broker never pushes. Each pass ([`tick`]), with
//! the names switch on and an active list held:
//!
//! 1. **Released names (A3b), first:** a served zone that is no longer in
//!    the list, or whose name there changed, stops being served and its
//!    chain is removed. [`on_names_changed`] does the same the moment a new
//!    list is applied, so a released name is never served until the next
//!    pass. (The broker revokes the old serial on its side.)
//! 2. **Per zone** (every zone but the box's own platform zone, whose
//!    legacy certificate keeps its own renewer; our OTHER platform zone,
//!    k5.dev on a k2.dev box, is asked and renewed here through the
//!    platform pair request, `zone_broker::request_platform_pair`):
//!    - a zone whose installed chain still checks out, whose names are the
//!      ones the list wants, and which is short of 2/3 of its lifetime (read
//!      from the chain) asks nothing. A newer `namesVersion` with the same
//!      names only updates the recorded version;
//!    - a zone with no chain, or whose names changed, waits about ten minutes
//!      after the last list change (so a list that is still settling is not
//!      chased), then asks. The box does no DNS check of its own: a name not
//!      live yet comes back `pending_dns` with `retryAfter`;
//!    - a refusal is retried per its reason ([`zone_broker::Reason::retry`]),
//!      after the broker's `retryAfter` (the box's own 60 s only when a
//!      retried reason comes without one); a reason that is not retried, or
//!      one outside the set, leaves the zone until the list changes.
//!
//! Off, shadow, no list or a revoked list: nothing here runs (acting on a
//! revoked list is a later step's).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use k2_core::tunnel::names::{self, Mode};
use k2_core::tunnel::zone_broker::{self, Missing, Retry, ZoneMeta, ZoneOutcome};
use k2_core::tunnel::zone_certs::{self, ZoneTarget};

/// When the renewer runs.
#[derive(Debug, Clone)]
pub struct Schedule {
    /// How often a quiet pass runs.
    pub check_every: Duration,
    /// How long after a list change a zone whose names changed waits.
    pub debounce: Duration,
    /// The waits after failed requests with no `retryAfter` (the last one
    /// repeats).
    pub backoff: Vec<Duration>,
}

impl Schedule {
    pub fn production() -> Schedule {
        Schedule {
            check_every: Duration::from_secs(10 * 60),
            debounce: Duration::from_secs(10 * 60),
            backoff: [60, 300, 900, 3600].into_iter().map(Duration::from_secs).collect(),
        }
    }

    fn backoff_after(&self, failures: u32) -> i64 {
        let i = (failures.max(1) as usize - 1).min(self.backoff.len().saturating_sub(1));
        self.backoff.get(i).map_or(3600, |d| d.as_secs() as i64)
    }
}

/// The longest `retryAfter` honoured as given (a day); longer is capped.
const RETRY_AFTER_MAX: u64 = 24 * 60 * 60;

/// The shortest `retryAfter` honoured; shorter is raised to it.
const RETRY_AFTER_MIN: u64 = 30;

/// After a reason that is not retried, the zone is not asked again for this
/// long, also when its chain falls due for renewal (or until the list's
/// version changes).
pub const NOT_RETRIED_FLOOR: i64 = 24 * 60 * 60;

#[derive(Debug, Clone, Default)]
struct ZoneState {
    /// Not before this time (Unix seconds).
    next_try: i64,
    failures: u32,
    challenge_retried: bool,
    /// Left until the list moves past this version.
    blocked_at: Option<u64>,
    /// The last names not covered, with their reasons.
    missing: Vec<Missing>,
}

#[derive(Debug, Default)]
struct Renewer {
    zones: BTreeMap<String, ZoneState>,
    /// When the held list last changed (Unix seconds).
    last_change: Option<i64>,
}

static RENEWER: Mutex<Renewer> = Mutex::new(Renewer { zones: BTreeMap::new(), last_change: None });
static WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

fn renewer() -> std::sync::MutexGuard<'static, Renewer> {
    RENEWER.lock().unwrap_or_else(|p| p.into_inner())
}

/// What one pass did for one zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Nothing to ask for.
    Fresh,
    /// Asked, and a chain for these names is served.
    Issued(Vec<String>),
    /// Asked; nothing issued.
    Refused(Vec<Missing>),
    /// Not asked yet: `retry` or `debounce`.
    Waiting(&'static str),
    /// Left until the list changes (a reason that is never retried).
    Blocked,
    /// The request failed (the broker, the chain, the box key).
    Failed(String),
}

/// A3b: stop serving every zone that is no longer this box's or whose name
/// changed, and remove its chain. Only with the switch on and an active
/// list. Returns the zones dropped.
pub fn drop_released() -> Vec<String> {
    let (mode, list) = (names::host_view().mode, names::current());
    let Some(list) = list.filter(|_| mode == Mode::On) else {
        return Vec::new();
    };
    let mut dropped = Vec::new();
    for (zone, primary) in crate::tunnel_zone_certs::served_primaries() {
        let still = list.entries.iter().any(|e| e.zone == zone && e.fqdn == primary);
        if !still && crate::tunnel_zone_certs::stop_serving(&zone) {
            zone_broker::forget(&zone);
            renewer().zones.remove(&zone);
            k2_core::log_debug!("[daemon/e2e] {primary} is no longer this box's name: stopped serving it");
            dropped.push(zone);
        }
    }
    dropped
}

/// The names hook: a new list was applied. Released names stop at once;
/// the renewer is woken and waits out the debounce for the rest. A box that
/// has no zone certificate yet (its first list) has nothing to keep steady,
/// so it does not wait.
pub fn on_names_changed() {
    let had = !crate::tunnel_zone_certs::served_zones().is_empty() || !renewer().zones.is_empty();
    drop_released();
    if had {
        renewer().last_change = Some(k2_core::tunnel::cert_broker::now_unix());
    }
    WAKE.notify_one();
}

/// `zone`'s target narrowed to what was last asked and issued (a 409 may
/// have trimmed the wildcard), when the record says so.
pub fn issued_target(target: &ZoneTarget) -> ZoneTarget {
    match zone_broker::read_meta(&target.zone) {
        Some(m)
            if m.asked.contains(&target.primary)
                && m.asked.iter().all(|n| target.names.contains(n)) =>
        {
            ZoneTarget { names: m.asked, ..target.clone() }
        }
        _ => target.clone(),
    }
}

/// When to renew a chain valid from `not_before` to `not_after`: at 2/3 of
/// its lifetime.
pub fn renew_at(not_before: i64, not_after: i64) -> i64 {
    not_before + (not_after - not_before) * 2 / 3
}

/// Set the zone's next try from what was not covered.
fn plan_retry(st: &mut ZoneState, missing: &[Missing], version: u64, now: i64, schedule: &Schedule) {
    st.missing = missing.to_vec();
    let mut next: Option<i64> = None;
    let mut blocked = false;
    for m in missing {
        let wait = m
            .retry_after
            .map_or_else(|| schedule.backoff_after(1), |s| s.clamp(RETRY_AFTER_MIN, RETRY_AFTER_MAX) as i64);
        match m.reason.retry() {
            Retry::Always => next = Some(next.map_or(now + wait, |n| n.min(now + wait))),
            Retry::Once if !st.challenge_retried => {
                st.challenge_retried = true;
                next = Some(next.map_or(now + wait, |n| n.min(now + wait)));
            }
            Retry::Once | Retry::Never => blocked = true,
        }
    }
    match next {
        Some(t) => st.next_try = t,
        None if blocked => {
            st.blocked_at = Some(version);
            st.next_try = now + NOT_RETRIED_FLOOR;
        }
        None => {}
    }
}

/// One pass at `now` (Unix seconds). Blocking: the broker call runs here.
pub fn tick(now: i64, schedule: &Schedule) -> BTreeMap<String, Step> {
    let mut out = BTreeMap::new();
    if k2_core::airgap::enabled() {
        return out;
    }
    // The switch first, without the token: a box with the switch off (and
    // no list it could hold) never reads the vault here.
    let quick = k2_core::tunnel::config::load_without_token().unwrap_or_default();
    let held = names::current();
    if names::mode_for(&quick) != Mode::On && (held.is_some() || !names::store_path().exists()) {
        return out;
    }
    let Ok(cfg) = k2_core::tunnel::config::load() else {
        return out;
    };
    zone_certs::sync_names(&cfg);
    let mode = names::mode_for(&cfg);
    let Some(list) = names::current().filter(|_| mode == Mode::On) else {
        return out;
    };
    if !k2_core::tunnel::e2e_enabled(&cfg) || cfg.subdomain.trim().is_empty() {
        return out;
    }
    drop_released();
    let key = match k2_core::tunnel::tls::load_or_generate_keypair() {
        Ok(k) => k,
        Err(e) => {
            k2_core::log_debug!("[daemon/e2e] zone certificates: the box key: {e}");
            return out;
        }
    };
    let last_change = renewer().last_change;
    for target in zone_certs::targets_in(mode, Some(&list)) {
        // Each broker attempt logs its own line: the path, and the outcome
        // or the broker's code (`zone_broker::provision`).
        let step = zone_step(&target, &cfg, list.version, &key, now, last_change, schedule);
        out.insert(target.zone.clone(), step);
    }
    out
}

fn zone_step(
    target: &ZoneTarget,
    cfg: &k2_core::tunnel::config::TunnelConfig,
    version: u64,
    key: &rcgen::KeyPair,
    now: i64,
    last_change: Option<i64>,
    schedule: &Schedule,
) -> Step {
    let issued = issued_target(target);
    let meta = zone_broker::read_meta(&target.zone);
    let checked = zone_certs::installed_checked(&issued, key);
    let names_changed = checked.is_none() || issued.names != target.names;
    let renew_due = checked.as_ref().is_some_and(|(_, c)| now >= renew_at(c.not_before, c.not_after));
    if !names_changed && !renew_due {
        if meta.as_ref().is_some_and(|m| m.names_version != version) {
            let _ = zone_broker::write_meta(&target.zone, &ZoneMeta { names_version: version, asked: issued.names.clone() });
        }
        if checked.is_some() && !crate::tunnel_zone_certs::served_zones().contains(&target.zone) {
            crate::tunnel_zone_certs::load_installed();
        }
        return Step::Fresh;
    }
    {
        let mut r = renewer();
        let st = r.zones.entry(target.zone.clone()).or_default();
        if st.blocked_at.is_some_and(|b| b != version) {
            *st = ZoneState::default();
        }
        if !renew_due && st.blocked_at == Some(version) {
            return Step::Blocked;
        }
        if now < st.next_try {
            return Step::Waiting("retry");
        }
    }
    if names_changed && last_change.is_some_and(|t| now < t + schedule.debounce.as_secs() as i64) {
        return Step::Waiting("debounce");
    }
    // F1: a chain held and not yet due already covers what a 409 would
    // issue again; the broker is then not asked for a fresh copy.
    let have = checked.as_ref().filter(|_| !renew_due).map(|(_, c)| c.names.clone());
    let result = zone_broker::provision(target, cfg, version, have.as_deref());
    let mut r = renewer();
    let st = r.zones.entry(target.zone.clone()).or_default();
    match result {
        Ok(ZoneOutcome::Issued(i)) => {
            st.failures = 0;
            st.next_try = 0;
            let asked = i.asked.clone();
            plan_retry(st, &i.missing, version, now, schedule);
            drop(r);
            let narrowed = ZoneTarget { names: asked.clone(), ..target.clone() };
            let step = match crate::tunnel_zone_certs::serve_installed(&narrowed, key) {
                Ok(true) => Step::Issued(asked),
                Ok(false) => Step::Failed("issued, but the installed chain does not check out".into()),
                Err(e) => Step::Failed(format!("issued but not served: {e}")),
            };
            if let Step::Failed(why) = &step {
                k2_core::log_debug!("[daemon/e2e] zone certificate for {}: {why}", target.zone);
            }
            step
        }
        Ok(ZoneOutcome::Refused(missing)) => {
            st.failures = 0;
            plan_retry(st, &missing, version, now, schedule);
            if st.blocked_at == Some(version) {
                k2_core::log_debug!(
                    "[daemon/e2e] zone certificate for {}: not asked again until the names list changes (or for a day)",
                    target.zone
                );
            }
            Step::Refused(missing)
        }
        Err(e) => {
            st.failures = st.failures.saturating_add(1);
            st.next_try = now + schedule.backoff_after(st.failures);
            Step::Failed(e.to_string())
        }
    }
}

/// Seconds until the next pass is due: the earliest retry, the end of the
/// debounce, or `check_every`.
fn next_wake(now: i64, schedule: &Schedule) -> Duration {
    let r = renewer();
    let mut at = now + schedule.check_every.as_secs() as i64;
    for st in r.zones.values() {
        if st.next_try > now {
            at = at.min(st.next_try);
        }
    }
    if let Some(t) = r.last_change {
        let end = t + schedule.debounce.as_secs() as i64;
        if end > now {
            at = at.min(end + 1);
        }
    }
    Duration::from_secs((at - now).max(1) as u64)
}

static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// Start the renewer (once per daemon) and register the names hook. A
/// pass runs at once, then when due or when a new list is applied.
pub fn start() {
    if STARTED.set(()).is_err() {
        return;
    }
    names::register_on_change(Box::new(on_names_changed));
    tokio::spawn(async move {
        let schedule = Schedule::production();
        loop {
            let s = schedule.clone();
            let pass = tokio::task::spawn_blocking(move || {
                tick(k2_core::tunnel::cert_broker::now_unix(), &s);
            })
            .await;
            if let Err(e) = pass {
                k2_core::log_debug!("[daemon/e2e] zone certificate pass failed: {e}");
            }
            let wait = next_wake(k2_core::tunnel::cert_broker::now_unix(), &schedule);
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = WAKE.notified() => {}
            }
        }
    });
}

/// Forget the renewer's state (tests).
#[cfg(test)]
pub(crate) fn reset_for_test() {
    *renewer() = Renewer::default();
}

#[cfg(test)]
#[path = "tunnel_zone_renewer_tests.rs"]
mod tests;
