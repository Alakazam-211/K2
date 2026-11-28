//! Croner-backed heartbeat due-evaluation — the SINGLE due-authority.
//!
//! History: 0.38.2 replaced the hand-rolled `is_past_deadline` (whose
//! `starting_deadline_secs` grace left heartbeats dark for 22+ days
//! after any long pause) with croner-backed "if now is at or past the
//! next occurrence after last_fired, fire". But a second, older
//! evaluator — `should_project_fire` in `crate::scheduler` — still ran
//! FIRST on every Lane-B tick and re-checked the schedule against
//! *today's calendar position* (minute-of-day, weekday, day-of-month).
//! Any miss that crossed a day/week/month boundary was silently dropped
//! as `skipped_schedule "window not open"` — a weekly Monday report
//! missed while the laptop was dead stayed dark until NEXT Monday.
//! (Full diagnosis: `.k2/notes/heartbeat-misfire-study.md`.)
//!
//! The reliability overhaul makes THIS module the only evaluator for
//! `workspace_heartbeats` rows (`should_project_fire` remains for the
//! project-level Lane A only). Semantics:
//!
//! - **Due iff an occurrence after the reference point is ≤ now.**
//!   Reference = the later of `last_fired` and `schedule_anchor_at`, or
//!   `created_at` when neither is set (a new heartbeat waits for its
//!   first scheduled slot — no fire-on-create). Heartbeat S2 (D4):
//!   enable, schedule edit and unarchive stamp `schedule_anchor_at`, so
//!   none of them fires a catch-up for slots missed while it was off.
//! - **Misses catch up once, within 12 hours** (Rosson D7, 2026-10-01,
//!   replacing the 2026-07 "always catch up" rule): after sleep or a
//!   daemon restart, the most recent missed occurrence fires ONE
//!   coalesced catch-up when it is at most [`MISSED_RUN_GRACE_SECS`]
//!   late. Older than that it is `SkippedMissed`: the tick audits a
//!   `skipped_missed` row and re-anchors the schedule at now. Fires
//!   more than [`ON_TIME_GRACE_SECS`] late are reported as `DueCatchUp`
//!   (audited `fired_catchup` with the originally-scheduled time) so
//!   the trail distinguishes on-time from recovered fires.
//! - **Firing windows**: an optional per-heartbeat `start`/`end`
//!   time-of-day pair in spec_json (the same keys the hourly frequency
//!   always had — now honored for every frequency). Occurrences whose
//!   scheduled time-of-day falls outside the window don't fire and
//!   don't count as missed; a due fire evaluated while the window is
//!   closed HOLDS (`HoldWindow`) until the window next opens, then
//!   fires once. No window = fire any hour.
//! - **Unparseable specs are loud**: `Invalid { reason }` instead of a
//!   silent false, so the tick can surface a visible error state.
//! - **No manual-fire latch**: manual launches stamp `last_fired`
//!   like any fire, and the next occurrence is computed from there —
//!   the once-per-day "manual fire consumes today's scheduled fire"
//!   behavior of the legacy gate is gone by design.

use crate::db::schema::AgentHeartbeat;
use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Timelike};
use croner::Cron;
use serde_json::Value;
use std::str::FromStr;

/// A fire at most this many seconds after its scheduled occurrence is
/// still "on time" (audited `fired`); anything later is a recovered
/// miss (audited `fired_catchup` with the originally-scheduled time).
/// 15 minutes absorbs tick cadence (60s default, user-configurable up
/// to a few minutes) plus spawn queueing without mislabeling a real
/// gap — a laptop that slept through a 9 AM fire and woke at 9:20
/// correctly reports a catch-up.
pub const ON_TIME_GRACE_SECS: i64 = 15 * 60;

/// Rosson D7 (2026-10-01): a missed occurrence still fires one catch-up
/// when it is at most this late. Older misses are skipped and audited
/// `skipped_missed`. 12 hours.
pub const MISSED_RUN_GRACE_SECS: i64 = 12 * 60 * 60;

/// 0278 — a one-time reminder has no next slot, so being late is better
/// than being skipped: it fires up to 24 hours late (with a "late by"
/// stamp), and beyond that retires as `missed` with a note to the owner.
/// Separate from [`MISSED_RUN_GRACE_SECS`], which is about repeats.
pub const REMINDER_LATE_GRACE_SECS: i64 = 24 * 60 * 60;

/// Iteration cap for the backward occurrence walk (latest in-window
/// occurrence). Generous — a window has to appear within this many
/// consecutive occurrences or we report `NotYet` rather than loop
/// unboundedly.
const WALK_CAP: usize = 5000;

/// Iteration cap for the forward "next in-window occurrence" walk.
/// Smaller than [`WALK_CAP`]: this value is display-only (`NotYet::next`)
/// and cron-mode steps each cost a croner search, so we bound the
/// worst case (a window the schedule can never land in) tightly.
const NEXT_WALK_CAP: usize = 400;

/// Result of evaluating one heartbeat row against a clock instant.
/// The tick loop maps these to fire decisions + audit rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DueStatus {
    /// Fire now; the occurrence is at most [`ON_TIME_GRACE_SECS`] old.
    Due {
        scheduled_for: DateTime<Local>,
    },
    /// Fire now, catching up a missed occurrence. When several were
    /// missed they coalesce to this single fire for the MOST RECENT
    /// missed occurrence (`missed_at` = its originally-scheduled time).
    DueCatchUp {
        missed_at: DateTime<Local>,
    },
    /// An occurrence is due (possibly a catch-up) but the firing
    /// window is currently closed — hold, don't fire, don't record a
    /// miss. Re-evaluates every tick; fires once the window opens.
    HoldWindow {
        scheduled_for: DateTime<Local>,
    },
    /// The most recent missed occurrence is more than
    /// [`MISSED_RUN_GRACE_SECS`] old (D7). Don't fire; the tick audits a
    /// `skipped_missed` row and re-anchors the schedule at now so the
    /// next slot is computed from here.
    SkippedMissed {
        missed_at: DateTime<Local>,
    },
    /// Nothing due. `next` is the next in-window occurrence when it
    /// could be computed (display/diagnostics only).
    NotYet {
        next: Option<DateTime<Local>>,
    },
    /// The row's frequency/spec_json can never produce an occurrence.
    /// The tick surfaces this as a visible `schedule_error` state
    /// instead of the pre-overhaul silent not-due.
    Invalid {
        reason: String,
    },
}

/// Optional per-heartbeat firing window (time-of-day range). Parsed
/// from spec_json `start`/`end` ("HH:MM"). Same in-window test the
/// legacy hourly gate used: `[start, end)`, with overnight wrap when
/// `start > end` (e.g. 22:00–06:00).
///
/// 0278: `window_days` (`["mon",..]`) limits the window to those weekdays,
/// and the row's `tz` is the zone the window is read in. Both are unset on
/// every row that existed before 0278, which keeps box-local, every day. The
/// key is `window_days`, not `days`: `days` already means the weekly
/// schedule's own days, and a weekly catch-up must not start holding for
/// next week's slot. Only the mail digest row sets these today.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FiringWindow {
    start_mins: u32,
    end_mins: u32,
    /// Monday-first: `days[0]` is Monday. `None` = every day.
    days: Option<[bool; 7]>,
    tz: Option<chrono_tz::Tz>,
}

impl FiringWindow {
    /// `Ok(None)` when the spec has no window keys; `Err` when a key
    /// is present but malformed (surfaced as `Invalid` — a typo'd
    /// window must not silently widen to always-open).
    fn parse(spec: &Value, tz: Option<&str>) -> Result<Option<Self>, String> {
        let start = spec.get("start").and_then(|s| s.as_str());
        let end = spec.get("end").and_then(|s| s.as_str());
        let raw_days = spec.get("window_days");
        if start.is_none() && end.is_none() && raw_days.is_none() {
            return Ok(None);
        }
        let start_mins = match start {
            Some(s) => parse_hhmm_mins(s)
                .ok_or_else(|| format!("firing window start '{s}' is not HH:MM"))?,
            None => 0,
        };
        let end_mins = match end {
            Some(s) => parse_hhmm_mins(s)
                .ok_or_else(|| format!("firing window end '{s}' is not HH:MM"))?,
            None => 24 * 60 - 1,
        };
        let days = match raw_days {
            None => None,
            Some(v) => Some(parse_window_days(v)?),
        };
        let tz = match tz.map(str::trim).filter(|t| !t.is_empty()) {
            None => None,
            Some(t) => Some(
                t.parse::<chrono_tz::Tz>()
                    .map_err(|_| format!("firing window zone '{t}' is not an IANA time zone"))?,
            ),
        };
        Ok(Some(FiringWindow { start_mins, end_mins, days, tz }))
    }

    /// Minute-of-day and weekday (Monday = 0) of `t` in the window's zone.
    fn local_parts(&self, t: DateTime<Local>) -> (u32, usize) {
        match self.tz {
            Some(tz) => {
                let z = t.with_timezone(&tz);
                (z.hour() * 60 + z.minute(), z.weekday().num_days_from_monday() as usize)
            }
            None => (t.hour() * 60 + t.minute(), t.weekday().num_days_from_monday() as usize),
        }
    }

    fn contains(&self, t: DateTime<Local>) -> bool {
        let (mins, weekday) = self.local_parts(t);
        let in_time = if self.start_mins <= self.end_mins {
            mins >= self.start_mins && mins < self.end_mins
        } else {
            // Overnight window (e.g. 22:00–06:00).
            mins >= self.start_mins || mins < self.end_mins
        };
        in_time && self.days.map_or(true, |d| d[weekday])
    }
}

/// `["mon","tue",…]` → Monday-first flags. An empty or unknown list is an
/// error: a typo must not widen to every day, or close the window forever.
fn parse_window_days(v: &Value) -> Result<[bool; 7], String> {
    const NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let arr = v.as_array().ok_or_else(|| "window_days must be a list of weekdays".to_string())?;
    if arr.is_empty() {
        return Err("window_days is empty".to_string());
    }
    let mut days = [false; 7];
    for item in arr {
        let name = item.as_str().map(str::to_ascii_lowercase).unwrap_or_default();
        let i = NAMES
            .iter()
            .position(|n| *n == name)
            .ok_or_else(|| format!("window_days has an unknown weekday {item}"))?;
        days[i] = true;
    }
    Ok(days)
}

/// Parse `HH:MM` → minute-of-day (0..=1439).
fn parse_hhmm_mins(s: &str) -> Option<u32> {
    let mut parts = s.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || h > 23 || m > 59 {
        return None;
    }
    Some(h * 60 + m)
}

/// Evaluate a heartbeat row against the wall clock. Runtime entry
/// point; tests inject `now` via [`evaluate_with_now`].
pub fn evaluate(hb: &AgentHeartbeat) -> DueStatus {
    evaluate_with_now(hb, Local::now())
}

/// Core due-evaluation with an explicit `now`. Pure — no DB, no IO.
pub fn evaluate_with_now(hb: &AgentHeartbeat, now: DateTime<Local>) -> DueStatus {
    let spec: Value = match serde_json::from_str(&hb.spec_json) {
        Ok(v) => v,
        Err(e) => {
            return DueStatus::Invalid {
                reason: format!("spec_json is not valid JSON: {e}"),
            }
        }
    };
    if hb.frequency == "once" {
        return evaluate_once(hb, now);
    }
    // A wake-when heartbeat has no clock (prd-heartbeat-when-v1 §4.4): its
    // check job decides. Never due here, so the tick never fires it and OS
    // wake planning ignores it.
    if hb.frequency == super::checks::FREQUENCY {
        return DueStatus::NotYet { next: None };
    }
    let window = match FiringWindow::parse(&spec, hb.tz.as_deref()) {
        Ok(w) => w,
        Err(reason) => return DueStatus::Invalid { reason },
    };

    let reference = schedule_reference(hb);

    // daily/weekly/monthly/yearly funnel through cron; hourly is a
    // pure interval after the reference point.
    match hb.frequency.as_str() {
        "hourly" => evaluate_interval(&spec, reference, now, window),
        "daily" | "weekly" | "monthly" | "yearly" => {
            let zone = match schedule_zone(hb) {
                Ok(z) => z,
                Err(reason) => return DueStatus::Invalid { reason },
            };
            evaluate_cron(&spec, &hb.frequency, reference, now, window, zone)
        }
        other => DueStatus::Invalid {
            reason: format!("unknown frequency '{other}'"),
        },
    }
}

/// 0.46.15: the zone a repeating schedule's wall-clock times (`time`,
/// `days`, …) are read in: the row's `tz` (`k2 heartbeat schedule add|edit
/// --tz`), else this machine's clock. A 14:15 America/New_York heartbeat
/// fires at 14:15 in New York wherever the laptop is. Writes validate the
/// zone; a stored one that doesn't parse is a loud `Invalid`, never a
/// silent fall back to the machine's zone.
fn schedule_zone(hb: &AgentHeartbeat) -> Result<Option<chrono_tz::Tz>, String> {
    match hb.tz.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        None => Ok(None),
        Some(t) => t
            .parse::<chrono_tz::Tz>()
            .map(Some)
            .map_err(|_| format!("schedule zone '{t}' is not an IANA time zone")),
    }
}

/// A cron schedule read in its zone. Occurrences come back as instants in
/// this machine's `Local` (what the evaluator compares), but are found on
/// the schedule zone's calendar, so the machine's own zone never moves them.
///
/// DST, in the schedule zone (croner's fixed-time rules): a slot inside a
/// spring-forward gap fires at the first instant after the gap; a slot in a
/// fall-back overlap fires once, at the earlier of the two instants.
struct ZonedCron {
    cron: Cron,
    tz: Option<chrono_tz::Tz>,
}

impl ZonedCron {
    /// The first occurrence after `t` (at or after it with `inclusive`).
    ///
    /// croner searches wall-clock time, so from inside a fall-back overlap
    /// (the repeated hour) it can answer the EARLIER instant of a slot that
    /// already went by before `t`. That slot had its one fire; the next is
    /// the following one.
    fn next(&self, t: &DateTime<Local>, inclusive: bool) -> Result<DateTime<Local>, String> {
        let found = self.raw_next(t, inclusive)?;
        if found < *t {
            return self.raw_next(&found, false);
        }
        Ok(found)
    }

    fn raw_next(&self, t: &DateTime<Local>, inclusive: bool) -> Result<DateTime<Local>, String> {
        match self.tz {
            Some(z) => self
                .cron
                .find_next_occurrence(&t.with_timezone(&z), inclusive)
                .map(|o| o.with_timezone(&Local)),
            None => self.cron.find_next_occurrence(t, inclusive),
        }
        .map_err(|e| e.to_string())
    }

    fn raw_prev(&self, t: &DateTime<Local>, inclusive: bool) -> Result<DateTime<Local>, String> {
        match self.tz {
            Some(z) => self
                .cron
                .find_previous_occurrence(&t.with_timezone(&z), inclusive)
                .map(|o| o.with_timezone(&Local)),
            None => self.cron.find_previous_occurrence(t, inclusive),
        }
        .map_err(|e| e.to_string())
    }

    /// The latest occurrence before `t` (at or before it with `inclusive`).
    ///
    /// croner's backward search lands a slot that falls in a spring-forward
    /// gap on the last second BEFORE the gap, while its forward search, and
    /// so the real fire, puts it at the first instant AFTER. Report the
    /// instant the slot really has, so a gap day's fire is stamped with when
    /// it fired and counted once. A real slot is on a whole minute, so it is
    /// never the last second before a gap.
    fn prev(&self, t: &DateTime<Local>, inclusive: bool) -> Result<DateTime<Local>, String> {
        let mut p = self.raw_prev(t, inclusive)?;
        for _ in 0..2 {
            if !self.just_before_gap(&p) {
                return Ok(p);
            }
            match self.next(&p, false) {
                Ok(n) if n < *t || (inclusive && n == *t) => return Ok(n),
                // That gap slot IS `t` (a cursor already moved to it): the
                // answer is the occurrence before it.
                Ok(n) if n == *t => p = self.raw_prev(&p, false)?,
                _ => return Ok(p),
            }
        }
        Ok(p)
    }

    /// True when the wall-clock second after `t` doesn't exist in the
    /// schedule zone (`t` is the last second before a spring-forward gap).
    fn just_before_gap(&self, t: &DateTime<Local>) -> bool {
        let one = Duration::seconds(1);
        match self.tz {
            Some(z) => {
                let after = t.with_timezone(&z).naive_local() + one;
                matches!(z.from_local_datetime(&after), chrono::LocalResult::None)
            }
            None => matches!(Local.from_local_datetime(&(t.naive_local() + one)), chrono::LocalResult::None),
        }
    }
}

/// 0278 — a reminder has one instant. Not before it; `Due` for
/// [`ON_TIME_GRACE_SECS`] after it; a late `DueCatchUp` up to
/// [`REMINDER_LATE_GRACE_SECS`] (W8: never `classify`'s 12 hours, which is
/// about repeats); `SkippedMissed` beyond that, which the tick turns into a
/// retirement with a note. A reminder that retired is never asked again: it
/// is archived, so `list_enabled` leaves it out.
fn evaluate_once(hb: &AgentHeartbeat, now: DateTime<Local>) -> DueStatus {
    let Some(at) = hb
        .fire_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Local))
    else {
        return DueStatus::Invalid { reason: "this reminder has no valid fire_at".to_string() };
    };
    if now < at {
        return DueStatus::NotYet { next: Some(at) };
    }
    let late = (now - at).num_seconds();
    if late > REMINDER_LATE_GRACE_SECS {
        DueStatus::SkippedMissed { missed_at: at }
    } else if late <= ON_TIME_GRACE_SECS {
        DueStatus::Due { scheduled_for: at }
    } else {
        DueStatus::DueCatchUp { missed_at: at }
    }
}

/// The point occurrences are computed AFTER: the later of `last_fired`
/// and `schedule_anchor_at` (S2, D4), else `created_at` — a freshly
/// created daily-09:00 heartbeat added at 15:00 waits for tomorrow's
/// 09:00 instead of firing immediately (first-fire semantics, owner
/// decision). Unparseable stamps are ignored rather than wedging the
/// row.
pub fn schedule_reference(hb: &AgentHeartbeat) -> DateTime<Local> {
    let parse = |s: Option<&str>| {
        s.and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Local))
    };
    let fired = parse(hb.last_fired.as_deref());
    let anchor = parse(hb.schedule_anchor_at.as_deref());
    match (fired, anchor) {
        (Some(f), Some(a)) => f.max(a),
        (Some(t), None) | (None, Some(t)) => t,
        (None, None) => Local
            .timestamp_opt(hb.created_at, 0)
            .single()
            .unwrap_or_else(Local::now),
    }
}

/// Heartbeat S3 (HB19/HB22): the FIRST in-window slot after the
/// reference point — when the row should have fired. A due or overdue
/// row stores this as `next_fire_at`, so the overdue clock starts at
/// the first missed slot and stays put until a fire (an interval row's
/// *latest* occurrence would slide forward every period and hide an
/// 8 h outage behind a value never more than one interval old).
/// `None` when the spec is invalid or no slot lands in the window.
pub fn first_slot_after_reference(hb: &AgentHeartbeat) -> Option<DateTime<Local>> {
    match evaluate_with_now(hb, schedule_reference(hb)) {
        DueStatus::NotYet { next } => next,
        _ => None,
    }
}

/// Interval mode (`hourly`): occurrences at `reference + k·every_seconds`.
fn evaluate_interval(
    spec: &Value,
    reference: DateTime<Local>,
    now: DateTime<Local>,
    window: Option<FiringWindow>,
) -> DueStatus {
    // Default preserved from the pre-overhaul evaluator so legacy rows
    // whose spec lacks the key keep their observed cadence.
    let every = spec
        .get("every_seconds")
        .and_then(|s| s.as_i64())
        .unwrap_or(3600);
    if every < 1 {
        return DueStatus::Invalid {
            reason: format!("every_seconds must be >= 1 (got {every})"),
        };
    }

    let elapsed = (now - reference).num_seconds();
    let k_max = elapsed / every; // occurrences elapsed since reference
    let occurrence = |k: i64| reference + Duration::seconds(k * every);

    if k_max < 1 {
        return DueStatus::NotYet {
            next: next_in_window(occurrence(1), |t| t + Duration::seconds(every), window),
        };
    }

    // Latest in-window occurrence ≤ now — walk backward from k_max.
    // Keep walking one hit further to learn whether MORE than one
    // in-window occurrence is pending (that's what distinguishes a
    // coalesced catch-up from an on-time fire for interval schedules,
    // whose latest occurrence is by construction never more than
    // `every` seconds old).
    let mut latest: Option<DateTime<Local>> = None;
    let mut multiple_pending = false;
    let mut k = k_max;
    let mut steps = 0usize;
    while k >= 1 && steps < WALK_CAP {
        let occ = occurrence(k);
        if window.map(|w| w.contains(occ)).unwrap_or(true) {
            if latest.is_none() {
                latest = Some(occ);
            } else {
                multiple_pending = true;
                break;
            }
        }
        k -= 1;
        steps += 1;
    }

    match latest {
        Some(occ) => classify(occ, now, window, multiple_pending),
        None => DueStatus::NotYet {
            next: next_in_window(
                occurrence(k_max + 1),
                |t| t + Duration::seconds(every),
                window,
            ),
        },
    }
}

/// Cron mode (`daily`/`weekly`/`monthly`/`yearly`): occurrences from
/// the translated cron expression via croner.
fn evaluate_cron(
    spec: &Value,
    frequency: &str,
    reference: DateTime<Local>,
    now: DateTime<Local>,
    window: Option<FiringWindow>,
    zone: Option<chrono_tz::Tz>,
) -> DueStatus {
    let expr = match build_cron_expression(spec, frequency) {
        Ok(e) => e,
        Err(reason) => return DueStatus::Invalid { reason },
    };
    let cron = match Cron::from_str(expr.as_str()) {
        Ok(c) => ZonedCron { cron: c, tz: zone },
        Err(e) => {
            return DueStatus::Invalid {
                reason: format!("cron expression '{expr}' rejected: {e}"),
            }
        }
    };

    // First occurrence strictly after the reference point. A croner
    // error here (search horizon exhausted — e.g. day 30 in February
    // only) means the schedule can never fire: say so loudly.
    let first = match cron.next(&reference, false) {
        Ok(t) => t,
        Err(e) => {
            return DueStatus::Invalid {
                reason: format!("schedule never occurs ({e})"),
            }
        }
    };
    if first > now {
        return DueStatus::NotYet {
            next: next_in_window(
                first,
                |t| cron.next(&t, false).unwrap_or(t + Duration::days(400)),
                window,
            ),
        };
    }

    // Latest in-window occurrence in (reference, now] — walk backward
    // from now. Multiple misses coalesce to this single occurrence;
    // we walk one in-window hit further to know whether more than one
    // is pending (a coalesced catch-up vs a single on-time fire).
    let mut cursor = match cron.prev(&now, true) {
        Ok(t) => t,
        Err(e) => {
            return DueStatus::Invalid {
                reason: format!("schedule never occurs ({e})"),
            }
        }
    };
    let mut latest: Option<DateTime<Local>> = None;
    let mut multiple_pending = false;
    let mut steps = 0usize;
    while cursor > reference && steps < WALK_CAP {
        if window.map(|w| w.contains(cursor)).unwrap_or(true) {
            if latest.is_none() {
                latest = Some(cursor);
            } else {
                multiple_pending = true;
                break;
            }
        }
        cursor = match cron.prev(&cursor, false) {
            Ok(t) => t,
            Err(_) => break,
        };
        steps += 1;
    }
    if let Some(occ) = latest {
        return classify(occ, now, window, multiple_pending);
    }

    // Every elapsed occurrence fell outside the window — nothing
    // missed, nothing due (owner decision: out-of-window occurrences
    // don't fire and don't count as missed).
    DueStatus::NotYet {
        next: next_in_window(
            cron.next(&now, false).unwrap_or(now + Duration::days(400)),
            |t| cron.next(&t, false).unwrap_or(t + Duration::days(400)),
            window,
        ),
    }
}

/// A due occurrence exists — decide between skip (too old, D7),
/// fire-now (on time / catch-up) and hold-for-window.
///
/// The 12-hour check comes first: a held occurrence that ages past the
/// catch-up window is skipped, not fired when the window next opens.
///
/// Catch-up when the fire is more than [`ON_TIME_GRACE_SECS`] behind
/// its occurrence, OR when more than one in-window occurrence is
/// pending (`multiple_pending`) — the latter is what makes a
/// long-paused interval schedule report a catch-up even though its
/// most recent occurrence is by construction always fresh.
fn classify(
    occurrence: DateTime<Local>,
    now: DateTime<Local>,
    window: Option<FiringWindow>,
    multiple_pending: bool,
) -> DueStatus {
    if (now - occurrence).num_seconds() > MISSED_RUN_GRACE_SECS {
        return DueStatus::SkippedMissed { missed_at: occurrence };
    }
    if let Some(w) = window {
        if !w.contains(now) {
            return DueStatus::HoldWindow { scheduled_for: occurrence };
        }
    }
    if !multiple_pending && (now - occurrence).num_seconds() <= ON_TIME_GRACE_SECS {
        DueStatus::Due { scheduled_for: occurrence }
    } else {
        DueStatus::DueCatchUp { missed_at: occurrence }
    }
}

/// Walk `start, advance(start), …` forward until an occurrence falls
/// inside the window (or the walk cap is hit). Used only for the
/// `NotYet::next` display value.
fn next_in_window(
    start: DateTime<Local>,
    advance: impl Fn(DateTime<Local>) -> DateTime<Local>,
    window: Option<FiringWindow>,
) -> Option<DateTime<Local>> {
    let Some(w) = window else { return Some(start) };
    let mut t = start;
    for _ in 0..NEXT_WALK_CAP {
        if w.contains(t) {
            return Some(t);
        }
        let n = advance(t);
        if n <= t {
            return None; // advance stalled — refuse to loop
        }
        t = n;
    }
    None
}

/// Heartbeat S2 (W3) — when this row will next fire on its own, for
/// planning the daemon's single OS wake event. Computed in memory from
/// the evaluator (S3 will store it). Window-aware and backoff-aware.
/// `Some(now)` = due right now. `None` = it will not fire on its own
/// (invalid spec, or no slot can be found).
pub fn next_fire_estimate(hb: &AgentHeartbeat, now: DateTime<Local>) -> Option<DateTime<Local>> {
    let at = match evaluate_with_now(hb, now) {
        DueStatus::Due { .. } | DueStatus::DueCatchUp { .. } => Some(now),
        DueStatus::NotYet { next } => next,
        DueStatus::HoldWindow { .. } => {
            let spec: Value = serde_json::from_str(&hb.spec_json).ok()?;
            let window = FiringWindow::parse(&spec, hb.tz.as_deref()).ok()??;
            Some(window_opens_after(window, now))
        }
        // A reminder past its late window retires at the next tick: nothing
        // to wake the machine for.
        DueStatus::SkippedMissed { .. } if hb.is_reminder() => None,
        // The tick re-anchors a skipped slot at now; plan from there.
        DueStatus::SkippedMissed { .. } => {
            let mut anchored = hb.clone();
            anchored.schedule_anchor_at = Some(now.to_rfc3339());
            match evaluate_with_now(&anchored, now) {
                DueStatus::NotYet { next } => next,
                _ => None,
            }
        }
        DueStatus::Invalid { .. } => None,
    }?;
    let retry = hb
        .next_retry_at
        .as_deref()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Local));
    Some(match retry {
        Some(r) if r > at => r,
        _ => at,
    })
}

/// True when `t` is inside this row's firing window (no window: always).
pub fn window_contains(hb: &AgentHeartbeat, t: DateTime<Local>) -> bool {
    let spec: Value = serde_json::from_str(&hb.spec_json).unwrap_or(Value::Null);
    match FiringWindow::parse(&spec, hb.tz.as_deref()) {
        Ok(Some(w)) => w.contains(t),
        // A window that can't be read is treated as closed, the safe answer
        // for "may this interrupt the agent now".
        Err(_) => false,
        Ok(None) => true,
    }
}

/// The next time at or after `now` the window opens (its `start`), on a
/// weekday the window allows, read in the window's zone.
fn window_opens_after(window: FiringWindow, now: DateTime<Local>) -> DateTime<Local> {
    let (h, m) = (window.start_mins / 60, window.start_mins % 60);
    let at_day = |d: chrono::NaiveDate| -> Option<DateTime<Local>> {
        let ndt = d.and_hms_opt(h, m, 0)?;
        match window.tz {
            // A start inside a spring-forward gap opens at the first instant
            // after the gap (03:00 EDT for a 02:30 New York start), the rule
            // the schedule's own slots follow; never a day later.
            Some(tz) => zoned_wall_instant(tz, ndt).map(|t| t.with_timezone(&Local)),
            None => Local.from_local_datetime(&ndt).earliest(),
        }
    };
    let today = match window.tz {
        Some(tz) => now.with_timezone(&tz).date_naive(),
        None => now.date_naive(),
    };
    // Today, then each later day; a week and a day covers every weekday set.
    let mut day = today;
    for _ in 0..8 {
        let allowed = window.days.map_or(true, |d| d[day.weekday().num_days_from_monday() as usize]);
        if allowed {
            if let Some(t) = at_day(day).filter(|t| *t > now) {
                return t;
            }
        }
        match day.succ_opt() {
            Some(next) => day = next,
            None => break,
        }
    }
    now + Duration::days(1)
}

/// `ndt` on `tz`'s wall clock as an instant: the earlier one in a fall-back
/// overlap; in a spring-forward gap, the first instant after the gap.
fn zoned_wall_instant(tz: chrono_tz::Tz, ndt: chrono::NaiveDateTime) -> Option<DateTime<chrono_tz::Tz>> {
    if let Some(t) = tz.from_local_datetime(&ndt).earliest() {
        return Some(t);
    }
    let mut probe = ndt;
    for _ in 0..(26 * 60) {
        probe += Duration::minutes(1);
        // Gaps start and end on whole minutes, so the first wall minute
        // that exists is the gap's end.
        if let Some(t) = tz.from_local_datetime(&probe).earliest() {
            return Some(t);
        }
    }
    None
}

/// Compute when this heartbeat is *next* due after a reference time
/// (typically `last_fired`). Kept for the audit/status surfaces that
/// show "next at HH:MM"; window-blind by design (it reports the raw
/// schedule). `None` = spec unparseable/unsupported.
pub fn next_fire_time_after(
    hb: &AgentHeartbeat,
    after: DateTime<Local>,
) -> Option<DateTime<Local>> {
    let spec: Value = serde_json::from_str(&hb.spec_json).ok()?;
    match hb.frequency.as_str() {
        "hourly" => {
            let every_secs = spec
                .get("every_seconds")
                .and_then(|s| s.as_i64())
                .unwrap_or(3600);
            Some(after + Duration::seconds(every_secs))
        }
        "daily" | "weekly" | "monthly" | "yearly" => {
            let expr = build_cron_expression(&spec, &hb.frequency).ok()?;
            let cron = ZonedCron { cron: Cron::from_str(expr.as_str()).ok()?, tz: schedule_zone(hb).ok()? };
            cron.next(&after, false).ok()
        }
        _ => None,
    }
}

/// Translate K2's spec_json shape into a 5-field cron expression
/// (`minute hour day-of-month month day-of-week`). `Err` carries a
/// human-readable reason surfaced through `DueStatus::Invalid` — the
/// overhaul's replacement for the old silent `None → not due`.
///
/// Supported spec shapes (superset of the pre-overhaul translator —
/// `days_of_month` arrays, ordinal weekdays, and yearly month lists
/// were previously only understood by the retired legacy gate, so
/// UI-created monthly/yearly rows silently degraded to day 1):
///
/// - `daily`:   `{ "time": "HH:MM" }` (+ optional `interval` N →
///   `*/N` on day-of-month, the closest cron can express)
/// - `weekly`:  `{ "time": "HH:MM", "days": ["mon","wed",...] }`
/// - `monthly`: `{ "time": "HH:MM", "days_of_month": [1,15] }` or
///   `{ "day_of_month": 15 }` or
///   `{ "ordinal": "first".."fourth"|"last", "ordinal_day": "mon".. }`
/// - `yearly`:  `{ "time": "HH:MM", "months": ["jan",...],
///   "days_of_month": [..] }` (or singular `month`/`day_of_month`)
fn build_cron_expression(spec: &Value, frequency: &str) -> Result<String, String> {
    let time_str = spec
        .get("time")
        .and_then(|s| s.as_str())
        .unwrap_or("09:00");
    let mins = parse_hhmm_mins(time_str)
        .ok_or_else(|| format!("time '{time_str}' is not HH:MM"))?;
    let (h, m) = (mins / 60, mins % 60);

    // Shared helper: `days_of_month` array (UI shape) with singular
    // `day_of_month` fallback (legacy shape).
    let dom_field = |default: &str| -> String {
        if let Some(arr) = spec.get("days_of_month").and_then(|d| d.as_array()) {
            let days: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_i64())
                .filter(|d| (1..=31).contains(d))
                .map(|d| d.to_string())
                .collect();
            if !days.is_empty() {
                return days.join(",");
            }
        }
        spec.get("day_of_month")
            .and_then(|d| d.as_i64())
            .map(|d| d.to_string())
            .unwrap_or_else(|| default.to_string())
    };

    match frequency {
        "daily" => {
            // Legacy `interval` (every N days) can't be expressed
            // exactly in cron; `*/N` on day-of-month is the closest
            // (matches the legacy gate's day-number-modulo jank —
            // both alias at month/year boundaries).
            let interval = spec.get("interval").and_then(|s| s.as_u64()).unwrap_or(1);
            if interval > 1 {
                Ok(format!("{m} {h} */{interval} * *"))
            } else {
                Ok(format!("{m} {h} * * *"))
            }
        }
        "weekly" => {
            let dow_part = spec
                .get("days")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    let names: Vec<String> = arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_uppercase))
                        .collect();
                    if names.is_empty() { "*".to_string() } else { names.join(",") }
                })
                .unwrap_or_else(|| "*".to_string());
            Ok(format!("{m} {h} * * {dow_part}"))
        }
        "monthly" => {
            // Ordinal shape ("first monday", "last fri") → croner's
            // `#`/`#L` day-of-week qualifiers.
            if let Some(ordinal) = spec.get("ordinal").and_then(|s| s.as_str()) {
                let ordinal_day = spec
                    .get("ordinal_day")
                    .and_then(|s| s.as_str())
                    .unwrap_or("day");
                return build_ordinal_expression(m, h, ordinal, ordinal_day);
            }
            Ok(format!("{m} {h} {} * *", dom_field("1")))
        }
        "yearly" => {
            let month_field = spec
                .get("months")
                .and_then(|d| d.as_array())
                .map(|arr| {
                    let names: Vec<String> = arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_uppercase))
                        .collect();
                    if names.is_empty() { "1".to_string() } else { names.join(",") }
                })
                .unwrap_or_else(|| {
                    spec.get("month")
                        .and_then(|d| d.as_i64())
                        .map(|mth| mth.to_string())
                        .unwrap_or_else(|| "1".to_string())
                });
            Ok(format!("{m} {h} {} {} *", dom_field("1"), month_field))
        }
        other => Err(format!("unsupported frequency '{other}'")),
    }
}

/// Ordinal monthly shapes → cron. `first`..`fourth` map to croner's
/// `DOW#N`; `last` maps to `DOW#L`. `ordinal_day` "day" uses plain
/// day-of-month (first day = 1st, last day = `L`); "weekday" uses the
/// `W` nearest-weekday qualifier where cron can express it.
fn build_ordinal_expression(
    m: u32,
    h: u32,
    ordinal: &str,
    ordinal_day: &str,
) -> Result<String, String> {
    let nth = match ordinal {
        "first" => "1",
        "second" => "2",
        "third" => "3",
        "fourth" => "4",
        "last" => "L",
        other => return Err(format!("unsupported ordinal '{other}'")),
    };
    match ordinal_day {
        "day" => {
            let dom = match ordinal {
                "first" => "1".to_string(),
                "second" => "8".to_string(),
                "third" => "15".to_string(),
                "fourth" => "22".to_string(),
                "last" => "L".to_string(),
                _ => unreachable!("ordinal validated above"),
            };
            Ok(format!("{m} {h} {dom} * *"))
        }
        "weekday" => match ordinal {
            // `W` = nearest weekday to the day — cron's closest
            // expressible reading of "first/last weekday of month".
            "first" => Ok(format!("{m} {h} 1W * *")),
            "last" => Ok(format!("{m} {h} LW * *")),
            other => Err(format!(
                "'{other} weekday' is not expressible as a cron schedule; \
                 pick a specific weekday or days of month"
            )),
        },
        day => {
            let dow = match day {
                "mon" | "monday" => "MON",
                "tue" | "tuesday" => "TUE",
                "wed" | "wednesday" => "WED",
                "thu" | "thursday" => "THU",
                "fri" | "friday" => "FRI",
                "sat" | "saturday" => "SAT",
                "sun" | "sunday" => "SUN",
                other => return Err(format!("unsupported ordinal day '{other}'")),
            };
            Ok(format!("{m} {h} * * {dow}#{nth}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn mk_heartbeat(frequency: &str, spec_json: &str, last_fired: Option<&str>) -> AgentHeartbeat {
        AgentHeartbeat {
            id: "test".to_string(),
            project_id: "p".to_string(),
            name: "test".to_string(),
            frequency: frequency.to_string(),
            spec_json: spec_json.to_string(),
            wakeup_path: ".k2so/agent/heartbeats/test/WAKEUP.md".to_string(),
            enabled: true,
            last_fired: last_fired.map(str::to_string),
            last_session_id: None,
            archived_at: None,
            // Created long ago so never-fired rows evaluate against a
            // realistic backlog unless a test overrides it.
            created_at: Local
                .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
                .single()
                .unwrap()
                .timestamp(),
            concurrency_policy: "forbid".to_string(),
            starting_deadline_secs: 600,
            active_deadline_secs: 30,
            in_flight_started_at: None,
            active_terminal_id: None,
            use_workspace_session: false,
            consecutive_failures: 0,
            next_retry_at: None,
            disabled_reason: None,
            schedule_error: None,
            session_provider: None,
            wait_reason: None,
            wait_detail: None,
            schedule_anchor_at: None,
            next_fire_at: None,
            wait_since: None,
            overdue_noted_at: None,
            kind: crate::db::schema::HEARTBEAT_KIND.to_string(),
            fire_at: None,
            tz: None,
            body: None,
            retired_at: None,
            retired_reason: None,
            created_by: String::new(),
        }
    }

    fn mk_now(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .expect("test datetime must be unambiguous")
    }

    fn is_fire_now(s: &DueStatus) -> bool {
        matches!(s, DueStatus::Due { .. } | DueStatus::DueCatchUp { .. })
    }

    /// A window whose start falls in a spring-forward gap in its zone opens
    /// at the first instant after the gap that day (02:30 New York on
    /// 2027-03-14 → 03:00 EDT, 07:00Z), never the next day's 02:30.
    #[test]
    fn window_start_in_a_spring_forward_gap_opens_after_the_gap_that_day() {
        let w = FiringWindow {
            start_mins: 2 * 60 + 30,
            end_mins: 6 * 60,
            days: None,
            tz: Some(chrono_tz::America::New_York),
        };
        let at = |s: &str| DateTime::parse_from_rfc3339(s).expect("instant").with_timezone(&Local);
        let opens = window_opens_after(w, at("2027-03-14T05:00:00Z"));
        assert_eq!(opens, at("2027-03-14T07:00:00Z"));
        // A normal day: 02:30 EDT.
        let opens = window_opens_after(w, at("2027-03-15T05:00:00Z"));
        assert_eq!(opens, at("2027-03-15T06:30:00Z"));
        // Fall back: a 01:30 start opens at the first 01:30 (EDT, 05:30Z).
        let w = FiringWindow { start_mins: 90, ..w };
        let opens = window_opens_after(w, at("2026-11-01T04:00:00Z"));
        assert_eq!(opens, at("2026-11-01T05:30:00Z"));
    }

    // ── The misfire-study trace matrix (§1.4), now with catch-up ──────
    //
    // Table-driven port of the five empirical traces: every previously
    // dropped case must now be a DueCatchUp for the most recent missed
    // occurrence.

    #[test]
    fn daily_slept_through_same_day_fires_on_time() {
        // Daily 09:00, last fired yesterday 09:00, now 09:05 today.
        let hb = mk_heartbeat(
            "daily",
            r#"{"time":"09:00"}"#,
            Some(&mk_now(2026, 7, 1, 9, 0).to_rfc3339()),
        );
        let now = mk_now(2026, 7, 2, 9, 5);
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::Due { scheduled_for: mk_now(2026, 7, 2, 9, 0) },
        );
    }

    #[test]
    fn daily_miss_across_day_boundary_catches_up() {
        // THE money case: daily 23:50, last fired 3 days ago, machine
        // dead through two occurrences, tick at 08:07 (before today's
        // 23:50, 8h17m after yesterday's). Legacy gate dropped this at
        // scheduler.rs:117; the single-authority evaluator fires a
        // catch-up for the MOST RECENT missed occurrence (yesterday 23:50).
        let hb = mk_heartbeat(
            "daily",
            r#"{"time":"23:50"}"#,
            Some(&mk_now(2026, 6, 29, 23, 50).to_rfc3339()),
        );
        let now = mk_now(2026, 7, 2, 8, 7);
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::DueCatchUp { missed_at: mk_now(2026, 7, 1, 23, 50) },
            "a cross-midnight miss must catch up, coalesced to the latest occurrence",
        );
    }

    #[test]
    fn weekly_missed_weekday_catches_up_next_day() {
        // Weekly Wed 09:00, last fired 8 days ago → Wed 2026-07-01 09:00
        // missed; tick at 20:00 that evening (11h late, inside the 12h
        // catch-up window). Legacy gate dropped this at
        // scheduler.rs:150 until NEXT Wednesday.
        let hb = mk_heartbeat(
            "weekly",
            r#"{"time":"09:00","days":["wed"]}"#,
            Some(&mk_now(2026, 6, 24, 9, 0).to_rfc3339()),
        );
        let now = mk_now(2026, 7, 1, 20, 0); // Wednesday evening
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::DueCatchUp { missed_at: mk_now(2026, 7, 1, 9, 0) },
        );
    }

    #[test]
    fn monthly_missed_dom_catches_up() {
        // Monthly 15th 09:00, dead at 09:00 on the 15th, tick at 18:00.
        let hb = mk_heartbeat(
            "monthly",
            r#"{"time":"09:00","days_of_month":[15]}"#,
            Some(&mk_now(2026, 5, 15, 9, 0).to_rfc3339()),
        );
        let now = mk_now(2026, 6, 15, 18, 0);
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::DueCatchUp { missed_at: mk_now(2026, 6, 15, 9, 0) },
        );
    }

    #[test]
    fn hourly_recovers_from_22_day_pause_as_catchup() {
        // The 0.38.2 case, still healthy: 22 days dark → due on the
        // first tick back, now correctly labeled a catch-up.
        let hb = mk_heartbeat(
            "hourly",
            r#"{"every_seconds":3600}"#,
            Some(&(Local::now() - Duration::days(22)).to_rfc3339()),
        );
        match evaluate(&hb) {
            DueStatus::DueCatchUp { missed_at } => {
                let lateness = (Local::now() - missed_at).num_seconds();
                assert!(
                    (0..3600 + ON_TIME_GRACE_SECS).contains(&lateness),
                    "coalesced catch-up must target the most recent occurrence \
                     (lateness={lateness}s)",
                );
            }
            other => panic!("22-day-stale hourly heartbeat must catch up, got {other:?}"),
        }
    }

    #[test]
    fn misses_older_than_12h_are_skipped_not_fired() {
        // D7 (2026-10-01): a weekly Monday report whose latest missed
        // Monday is 3 days old does NOT fire a surprise catch-up on
        // Thursday. It is skipped (audited) and the schedule moves on.
        let hb = mk_heartbeat(
            "weekly",
            r#"{"time":"09:00","days":["mon"]}"#,
            Some(&mk_now(2026, 5, 18, 9, 0).to_rfc3339()), // a Monday
        );
        let now = mk_now(2026, 7, 2, 12, 0); // Thursday, ~6.5 weeks later
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::SkippedMissed { missed_at: mk_now(2026, 6, 29, 9, 0) },
            "a miss more than 12h old must be skipped, not fired",
        );
    }

    #[test]
    fn miss_at_the_12h_edge_fires_and_one_minute_later_skips() {
        // Daily 09:00 missed. 21:00 is exactly 12h late → still one
        // catch-up. 21:01 is past the window → skipped.
        let hb = mk_heartbeat(
            "daily",
            r#"{"time":"09:00"}"#,
            Some(&mk_now(2026, 7, 1, 9, 0).to_rfc3339()),
        );
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 2, 21, 0)),
            DueStatus::DueCatchUp { missed_at: mk_now(2026, 7, 2, 9, 0) },
        );
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 2, 21, 1)),
            DueStatus::SkippedMissed { missed_at: mk_now(2026, 7, 2, 9, 0) },
        );
    }

    #[test]
    fn enable_or_edit_anchor_waits_for_the_next_slot() {
        // D4: a daily 09:00 row last fired a week ago, re-enabled (or
        // edited) at 10:00 today. Without the anchor, today's 09:00
        // would be a 1h-late catch-up. With it, the next fire is
        // tomorrow 09:00.
        let mut hb = mk_heartbeat(
            "daily",
            r#"{"time":"09:00"}"#,
            Some(&mk_now(2026, 6, 25, 9, 0).to_rfc3339()),
        );
        let anchored_at = mk_now(2026, 7, 2, 10, 0);
        hb.schedule_anchor_at = Some(anchored_at.to_rfc3339());
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 2, 10, 1)),
            DueStatus::NotYet { next: Some(mk_now(2026, 7, 3, 9, 0)) },
            "an anchor after the missed slot must suppress the catch-up",
        );
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 3, 9, 1)),
            DueStatus::Due { scheduled_for: mk_now(2026, 7, 3, 9, 0) },
            "the next real slot still fires",
        );
        // An anchor OLDER than last_fired changes nothing.
        hb.schedule_anchor_at = Some(mk_now(2026, 6, 1, 0, 0).to_rfc3339());
        assert_eq!(schedule_reference(&hb), mk_now(2026, 6, 25, 9, 0));
    }

    #[test]
    fn hourly_interval_after_long_sleep_still_catches_up() {
        // An every-minute heartbeat after a 3h sleep: its latest missed
        // occurrence is under a minute old, so it fires one catch-up
        // (multiple slots pending), never a skip.
        let hb = mk_heartbeat(
            "hourly",
            r#"{"every_seconds":60}"#,
            Some(&mk_now(2026, 7, 2, 6, 0).to_rfc3339()),
        );
        let s = evaluate_with_now(&hb, mk_now(2026, 7, 2, 9, 0));
        assert!(matches!(s, DueStatus::DueCatchUp { .. }), "got {s:?}");
    }

    // ── On-time vs catch-up boundary ──────────────────────────────────

    #[test]
    fn hourly_fires_on_time_within_grace() {
        let hb = mk_heartbeat(
            "hourly",
            r#"{"every_seconds":3600}"#,
            Some(&(Local::now() - Duration::seconds(3660)).to_rfc3339()),
        );
        assert!(
            matches!(evaluate(&hb), DueStatus::Due { .. }),
            "60s late is on-time, not a catch-up",
        );
    }

    #[test]
    fn hourly_not_yet_due_within_interval() {
        let hb = mk_heartbeat(
            "hourly",
            r#"{"every_seconds":3600}"#,
            Some(&(Local::now() - Duration::minutes(30)).to_rfc3339()),
        );
        assert!(matches!(evaluate(&hb), DueStatus::NotYet { .. }));
    }

    // ── First-fire semantics ──────────────────────────────────────────

    #[test]
    fn never_fired_waits_for_first_scheduled_slot() {
        // Daily 09:00 created today at 08:00, evaluated at 08:30 —
        // must NOT fire on create; first slot is 09:00.
        let mut hb = mk_heartbeat("daily", r#"{"time":"09:00"}"#, None);
        hb.created_at = mk_now(2026, 7, 2, 8, 0).timestamp();
        let now = mk_now(2026, 7, 2, 8, 30);
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::NotYet { next: Some(mk_now(2026, 7, 2, 9, 0)) },
        );
    }

    #[test]
    fn never_fired_created_after_todays_slot_waits_for_tomorrow() {
        // Daily 09:00 created at 15:00 — pre-overhaul this fired
        // immediately (gate passed since now ≥ 09:00); now it waits
        // for tomorrow 09:00.
        let mut hb = mk_heartbeat("daily", r#"{"time":"09:00"}"#, None);
        hb.created_at = mk_now(2026, 7, 2, 15, 0).timestamp();
        let now = mk_now(2026, 7, 2, 15, 5);
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::NotYet { next: Some(mk_now(2026, 7, 3, 9, 0)) },
        );
    }

    #[test]
    fn never_fired_missed_first_slot_catches_up() {
        // Created before the slot, machine dead through it → the first
        // occurrence itself catches up (6h late, inside the 12h window).
        let mut hb = mk_heartbeat("daily", r#"{"time":"09:00"}"#, None);
        hb.created_at = mk_now(2026, 7, 1, 8, 0).timestamp();
        let now = mk_now(2026, 7, 1, 15, 0);
        assert_eq!(
            evaluate_with_now(&hb, now),
            DueStatus::DueCatchUp { missed_at: mk_now(2026, 7, 1, 9, 0) },
        );
    }

    #[test]
    fn hourly_never_fired_waits_one_interval_from_create() {
        let mut hb = mk_heartbeat("hourly", r#"{"every_seconds":3600}"#, None);
        hb.created_at = (Local::now() - Duration::minutes(10)).timestamp();
        assert!(
            matches!(evaluate(&hb), DueStatus::NotYet { .. }),
            "a fresh hourly heartbeat waits every_seconds before its first fire",
        );
    }

    // ── Firing windows ────────────────────────────────────────────────

    #[test]
    fn window_blocks_fire_outside_and_allows_inside() {
        // Hourly every 30 min, window 09:00–17:00.
        let spec = r#"{"every_seconds":1800,"start":"09:00","end":"17:00"}"#;
        let hb = mk_heartbeat(
            "hourly",
            spec,
            Some(&mk_now(2026, 7, 2, 10, 0).to_rfc3339()),
        );
        // 10:35 — occurrence 10:30 in window, now in window → fire.
        assert!(is_fire_now(&evaluate_with_now(&hb, mk_now(2026, 7, 2, 10, 35))));
        // 18:05 — occurrences since 17:00 are out-of-window; the last
        // in-window one (16:30/17:00 boundary aside) is stale but the
        // clock is OUTSIDE the window → hold, don't fire at 6 PM.
        let evening = evaluate_with_now(&hb, mk_now(2026, 7, 2, 18, 5));
        assert!(
            matches!(evening, DueStatus::HoldWindow { .. }),
            "outside the window a due occurrence must hold, got {evening:?}",
        );
    }

    #[test]
    fn out_of_window_occurrences_do_not_count_as_missed() {
        // Daily 20:00 with window 09:00–17:00: the 20:00 occurrence is
        // never in-window, so nothing is ever due — and critically,
        // nothing is recorded as missed. (A schedule whose time is
        // outside its own window is user error surfaced by NotYet/next
        // = None, not by phantom catch-ups.)
        let hb = mk_heartbeat(
            "daily",
            r#"{"time":"20:00","start":"09:00","end":"17:00"}"#,
            Some(&mk_now(2026, 7, 1, 20, 0).to_rfc3339()),
        );
        let s = evaluate_with_now(&hb, mk_now(2026, 7, 2, 21, 0));
        assert!(
            matches!(s, DueStatus::NotYet { .. }),
            "out-of-window occurrences neither fire nor count as missed, got {s:?}",
        );
    }

    #[test]
    fn catchup_landing_outside_window_holds_until_open() {
        // Daily 10:00 with window 09:00–17:00. Missed yesterday's
        // 10:00; machine wakes at 20:00 (window closed) → HOLD.
        let hb = mk_heartbeat(
            "daily",
            r#"{"time":"10:00","start":"09:00","end":"17:00"}"#,
            Some(&mk_now(2026, 6, 30, 10, 0).to_rfc3339()),
        );
        let held = evaluate_with_now(&hb, mk_now(2026, 7, 1, 20, 0));
        assert_eq!(
            held,
            DueStatus::HoldWindow { scheduled_for: mk_now(2026, 7, 1, 10, 0) },
        );
        // D7: by 09:01 next morning the held occurrence is 23h old —
        // past the 12h catch-up window — so it is skipped, not fired.
        let next_morning = evaluate_with_now(&hb, mk_now(2026, 7, 2, 9, 1));
        assert_eq!(
            next_morning,
            DueStatus::SkippedMissed { missed_at: mk_now(2026, 7, 1, 10, 0) },
        );
        // Inside the 12h window with the window open again → fires.
        let overnight = mk_heartbeat(
            "daily",
            r#"{"time":"23:00","start":"22:00","end":"02:00"}"#,
            Some(&mk_now(2026, 6, 30, 23, 0).to_rfc3339()),
        );
        assert_eq!(
            evaluate_with_now(&overnight, mk_now(2026, 7, 1, 23, 10)),
            DueStatus::Due { scheduled_for: mk_now(2026, 7, 1, 23, 0) },
        );
    }

    #[test]
    fn overnight_window_wraps_midnight() {
        // Window 22:00–06:00; hourly every hour, last fired 23:00.
        let hb = mk_heartbeat(
            "hourly",
            r#"{"every_seconds":3600,"start":"22:00","end":"06:00"}"#,
            Some(&mk_now(2026, 7, 1, 23, 0).to_rfc3339()),
        );
        // 00:05 — occurrence 00:00 inside the wrapped window → fire.
        assert!(is_fire_now(&evaluate_with_now(&hb, mk_now(2026, 7, 2, 0, 5))));
        // 12:00 — outside the window → hold/not-yet, never fire.
        let noon = evaluate_with_now(&hb, mk_now(2026, 7, 2, 12, 0));
        assert!(!is_fire_now(&noon), "noon is outside 22:00–06:00, got {noon:?}");
    }

    #[test]
    fn malformed_window_is_invalid_not_always_open() {
        let hb = mk_heartbeat(
            "hourly",
            r#"{"every_seconds":60,"start":"9am","end":"17:00"}"#,
            Some(&(Local::now() - Duration::hours(1)).to_rfc3339()),
        );
        assert!(
            matches!(evaluate(&hb), DueStatus::Invalid { .. }),
            "a typo'd window must be a visible error, not silently always-open",
        );
    }

    // ── Manual-fire independence (latch removal) ──────────────────────

    #[test]
    fn manual_fire_before_slot_does_not_consume_scheduled_fire() {
        // Daily 09:00; manual launch stamped last_fired at 07:30 the
        // same day. The legacy once-per-day latch (scheduler.rs:122)
        // would block until tomorrow; croner semantics fire the 09:00
        // occurrence normally.
        let hb = mk_heartbeat(
            "daily",
            r#"{"time":"09:00"}"#,
            Some(&mk_now(2026, 7, 2, 7, 30).to_rfc3339()),
        );
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 2, 9, 2)),
            DueStatus::Due { scheduled_for: mk_now(2026, 7, 2, 9, 0) },
            "a morning manual launch must not consume the day's scheduled fire",
        );
    }

    #[test]
    fn scheduled_fire_not_double_fired_after_it_ran() {
        // …and once the 09:00 fire has stamped last_fired, the next
        // occurrence is tomorrow — no double fire.
        let hb = mk_heartbeat(
            "daily",
            r#"{"time":"09:00"}"#,
            Some(&mk_now(2026, 7, 2, 9, 0).to_rfc3339()),
        );
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 2, 9, 3)),
            DueStatus::NotYet { next: Some(mk_now(2026, 7, 3, 9, 0)) },
        );
    }

    // ── Invalid specs are loud ────────────────────────────────────────

    #[test]
    fn unknown_frequency_is_invalid() {
        let hb = mk_heartbeat("alien", r#"{"every_seconds":1}"#, None);
        assert!(matches!(evaluate(&hb), DueStatus::Invalid { .. }));
    }

    #[test]
    fn non_json_spec_is_invalid() {
        let hb = mk_heartbeat("daily", "{not json", None);
        assert!(matches!(evaluate(&hb), DueStatus::Invalid { .. }));
    }

    #[test]
    fn bad_time_is_invalid() {
        let hb = mk_heartbeat("daily", r#"{"time":"25:99"}"#, None);
        assert!(matches!(evaluate(&hb), DueStatus::Invalid { .. }));
    }

    #[test]
    fn impossible_date_is_invalid_not_silent() {
        // Feb 30 never occurs — croner's search horizon errors and we
        // surface it instead of ticking not_due forever.
        let hb = mk_heartbeat(
            "yearly",
            r#"{"time":"09:00","day_of_month":30,"month":2}"#,
            Some(&mk_now(2026, 1, 1, 9, 0).to_rfc3339()),
        );
        assert!(
            matches!(evaluate_with_now(&hb, mk_now(2026, 7, 2, 9, 0)), DueStatus::Invalid { .. }),
        );
    }

    #[test]
    fn hourly_defaults_to_3600_for_specless_rows() {
        // Legacy rows whose spec lacks every_seconds keep the 1h
        // default rather than turning Invalid.
        let hb = mk_heartbeat(
            "hourly",
            r#"{"garbage":true}"#,
            Some(&Local::now().to_rfc3339()),
        );
        assert!(matches!(evaluate(&hb), DueStatus::NotYet { .. }));
    }

    // ── Spec-shape coverage the legacy translator dropped ─────────────

    #[test]
    fn monthly_days_of_month_array_is_honored() {
        // UI-created monthly rows use `days_of_month`; the old
        // translator only read singular `day_of_month` and silently
        // defaulted to day 1.
        let hb = mk_heartbeat(
            "monthly",
            r#"{"time":"09:00","days_of_month":[10,20]}"#,
            Some(&mk_now(2026, 6, 20, 9, 0).to_rfc3339()),
        );
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 10, 9, 1)),
            DueStatus::Due { scheduled_for: mk_now(2026, 7, 10, 9, 0) },
        );
        assert!(matches!(
            evaluate_with_now(&hb, mk_now(2026, 7, 9, 9, 1)),
            DueStatus::NotYet { .. },
        ));
    }

    #[test]
    fn ordinal_first_monday_translates() {
        // 2026-07-06 is the first Monday of July.
        let hb = mk_heartbeat(
            "monthly",
            r#"{"time":"09:00","ordinal":"first","ordinal_day":"mon"}"#,
            Some(&mk_now(2026, 6, 1, 9, 0).to_rfc3339()),
        );
        match evaluate_with_now(&hb, mk_now(2026, 7, 2, 9, 0)) {
            // June's first Monday (June 1) is after last_fired?  No —
            // last_fired IS June 1 09:00, so next occurrence = July 6.
            DueStatus::NotYet { next } => {
                assert_eq!(next, Some(mk_now(2026, 7, 6, 9, 0)));
            }
            other => panic!("expected NotYet(next=first Monday of July), got {other:?}"),
        }
    }

    #[test]
    fn yearly_months_array_is_honored() {
        let hb = mk_heartbeat(
            "yearly",
            r#"{"time":"09:00","months":["jul"],"days_of_month":[1]}"#,
            Some(&mk_now(2025, 7, 1, 9, 0).to_rfc3339()),
        );
        // 3h after the July 1 slot: inside the 12h catch-up window (D7).
        assert_eq!(
            evaluate_with_now(&hb, mk_now(2026, 7, 1, 12, 0)),
            DueStatus::DueCatchUp { missed_at: mk_now(2026, 7, 1, 9, 0) },
        );
    }

    // ── next_fire_time_after (status display helper) ──────────────────

    #[test]
    fn next_fire_time_after_daily() {
        let yesterday_9am = mk_now(2026, 5, 18, 9, 0);
        let hb = mk_heartbeat("daily", r#"{"time":"09:00"}"#, Some(&yesterday_9am.to_rfc3339()));
        let next = next_fire_time_after(&hb, yesterday_9am)
            .expect("daily schedule should parse via croner");
        assert_eq!(next, mk_now(2026, 5, 19, 9, 0));
    }

    // ── next_fire_estimate (S2 wake planning) ─────────────────────────

    #[test]
    fn next_fire_estimate_covers_each_state() {
        // Not yet due → the next slot.
        let hb = mk_heartbeat("daily", r#"{"time":"09:00"}"#, Some(&mk_now(2026, 7, 2, 9, 0).to_rfc3339()));
        assert_eq!(next_fire_estimate(&hb, mk_now(2026, 7, 2, 12, 0)), Some(mk_now(2026, 7, 3, 9, 0)));
        // Due now → now.
        assert_eq!(next_fire_estimate(&hb, mk_now(2026, 7, 3, 9, 1)), Some(mk_now(2026, 7, 3, 9, 1)));
        // Held for a closed window → when the window opens.
        let held = mk_heartbeat(
            "daily",
            r#"{"time":"10:00","start":"09:00","end":"17:00"}"#,
            Some(&mk_now(2026, 6, 30, 10, 0).to_rfc3339()),
        );
        assert_eq!(next_fire_estimate(&held, mk_now(2026, 7, 1, 20, 0)), Some(mk_now(2026, 7, 2, 9, 0)));
        // Skipped (latest miss 13 h old) → the next slot after now.
        let old = mk_heartbeat("daily", r#"{"time":"09:00"}"#, Some(&mk_now(2026, 6, 1, 9, 0).to_rfc3339()));
        assert_eq!(next_fire_estimate(&old, mk_now(2026, 7, 2, 22, 0)), Some(mk_now(2026, 7, 3, 9, 0)));
        // A 3 h old miss is a catch-up, due now.
        assert_eq!(next_fire_estimate(&old, mk_now(2026, 7, 2, 12, 0)), Some(mk_now(2026, 7, 2, 12, 0)));
        // Backoff later than the slot wins.
        let mut backoff = hb.clone();
        backoff.next_retry_at = Some(mk_now(2026, 7, 3, 9, 8).to_rfc3339());
        assert_eq!(next_fire_estimate(&backoff, mk_now(2026, 7, 2, 12, 0)), Some(mk_now(2026, 7, 3, 9, 8)));
        // Invalid → never.
        let bad = mk_heartbeat("list", "{}", None);
        assert_eq!(next_fire_estimate(&bad, mk_now(2026, 7, 2, 12, 0)), None);
    }
}
