//! `scheduleText`: a schedule in words, the ONE describer for heartbeats and
//! jobs (prd-heartbeat-when-v1 §14, K2 Design's "Schedule words" table in
//! k2-design `jobs-beside-heartbeats/design.md`). The daemon adds it to every
//! heartbeat and job reply, so the drawer, Settings, the projects table and
//! the CLI all say the same thing. The raw form (spec or cron) stays beside
//! it for tooltips and the sheet's facts.
//!
//! Rules (the table's):
//! - Short, capital first letter, no full stop.
//! - 12-hour times, ":00" dropped ("9 AM", "9:30 AM"); noon "12 PM",
//!   midnight "12 AM". Times are the schedule's own zone; the zone is never
//!   named here (a client adds it when it differs from the viewer's).
//! - Day names Mon … Sun, month names Jan … Dec.
//! - An interval ("Every day") never has a time; a clock schedule ("Daily
//!   9 AM") always has one.
//! - A cron maps to these words only when every field does; anything else
//!   stays raw and whole (never half-translated).

use serde_json::Value;

use crate::jobs::Schedule;

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// A job's schedule in words.
pub fn for_job(schedule: &Schedule) -> String {
    match schedule {
        Schedule::Every(secs) => interval(*secs),
        Schedule::Cron(expr) => cron(expr),
    }
}

/// A heartbeat row's schedule in words (`frequency` + `spec_json`).
/// A spec K2 can't read says its frequency ("Daily"), never a guess.
pub fn for_heartbeat(frequency: &str, spec_json: &str) -> String {
    let Ok(spec) = serde_json::from_str::<Value>(spec_json) else { return capitalised(frequency) };
    let time = || clock(spec.get("time").and_then(Value::as_str).unwrap_or("09:00"));
    let text = match frequency {
        "hourly" => {
            let every = spec.get("every_seconds").and_then(Value::as_u64).unwrap_or(3600);
            let words = interval(every);
            match window(&spec) {
                Some(w) => Some(format!("{words}, {w}")),
                None => Some(words),
            }
        }
        "daily" => time().map(|t| match spec.get("interval").and_then(Value::as_u64).filter(|n| *n > 1) {
            Some(n) => format!("Every {n} days at {t}"),
            None => format!("Daily {t}"),
        }),
        "weekly" => {
            let days: Vec<&str> = spec.get("days").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
            // No days = every day (the cron is `*`).
            time().map(|t| match day_flags(&days) {
                Some(flags) => format!("{} {t}", weekly_words(flags)),
                None => format!("Daily {t}"),
            })
        }
        "monthly" => time().and_then(|t| monthly_words(&spec).map(|d| format!("Monthly on {d}, {t}"))),
        "yearly" => time().and_then(|t| yearly_words(&spec).map(|d| format!("Yearly on {d}, {t}"))),
        "once" => Some("Once".to_string()),
        _ => None,
    };
    let Some(text) = text else { return capitalised(frequency) };
    match (frequency, window(&spec)) {
        ("hourly", _) | (_, None) => text,
        (_, Some(w)) => format!("{text}, only {w}"),
    }
}

/// A wake-when heartbeat's words for its check's schedule: "Checks every
/// 5m", "Checks weekdays 9 AM", "Checks Mon 6 PM". The first word is lower
/// case unless it is a day or month name (or a raw cron).
pub fn checks(schedule_text: &str) -> String {
    let first = schedule_text.split(&[' ', ',', '–'][..]).next().unwrap_or("");
    let keep = DAYS.contains(&first) || MONTHS.contains(&first) || first.starts_with(|c: char| !c.is_ascii_uppercase());
    if keep {
        return format!("Checks {schedule_text}");
    }
    let mut cs = schedule_text.chars();
    match cs.next() {
        Some(c) => format!("Checks {}{}", c.to_ascii_lowercase(), cs.as_str()),
        None => "Checks".to_string(),
    }
}

/// An interval: "Every 5m", "Every hour", "Every 2h", "Every 1h 30m",
/// "Every day", "Every 3 days".
pub fn interval(secs: u64) -> String {
    let secs = secs.max(1);
    if secs.is_multiple_of(86_400) {
        return match secs / 86_400 {
            1 => "Every day".to_string(),
            n => format!("Every {n} days"),
        };
    }
    if secs == 3600 {
        return "Every hour".to_string();
    }
    let (d, h, m, s) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60, secs % 60);
    let mut parts = vec![];
    if d > 0 {
        parts.push(format!("{d}d"));
    }
    if h > 0 {
        parts.push(format!("{h}h"));
    }
    if m > 0 {
        parts.push(format!("{m}m"));
    }
    if s > 0 {
        parts.push(format!("{s}s"));
    }
    format!("Every {}", parts.join(" "))
}

/// "HH:MM" → "9 AM" / "9:30 AM" / "12 PM" / "12 AM". `None` when it isn't
/// a time.
fn clock(hhmm: &str) -> Option<String> {
    let (h, m) = hhmm.trim().split_once(':')?;
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    if h > 24 || m > 59 || (h == 24 && m != 0) {
        return None;
    }
    Some(clock_hm(h % 24, m))
}

fn clock_hm(h: u32, m: u32) -> String {
    let ap = if h >= 12 { "PM" } else { "AM" };
    let h12 = match h % 12 {
        0 => 12,
        x => x,
    };
    if m == 0 {
        format!("{h12} {ap}")
    } else {
        format!("{h12}:{m:02} {ap}")
    }
}

/// A firing window ("1 AM–11 PM"), or `None` when there is none or it is
/// the whole day.
fn window(spec: &Value) -> Option<String> {
    let start = spec.get("start").and_then(Value::as_str);
    let end = spec.get("end").and_then(Value::as_str);
    if start.is_none() && end.is_none() {
        return None;
    }
    let start = start.unwrap_or("00:00");
    let end = end.unwrap_or("23:59");
    if matches!(start, "00:00" | "0:00") && matches!(end, "23:59" | "24:00") {
        return None;
    }
    Some(format!("{}–{}", clock(start)?, clock(end)?))
}

/// Day names (`mon`, `Monday`, `MON`) → Monday-first flags. `None` when
/// the list is empty; an unknown name is skipped (the cron skips it too).
fn day_flags(names: &[&str]) -> Option<[bool; 7]> {
    let mut f = [false; 7];
    for n in names {
        let k = n.trim().to_ascii_lowercase();
        let k = k.get(..3).unwrap_or(&k);
        if let Some(i) = DAYS.iter().position(|d| d.eq_ignore_ascii_case(k)) {
            f[i] = true;
        }
    }
    f.iter().any(|x| *x).then_some(f)
}

/// Monday-first day flags in words: "Daily", "Weekdays", "Weekends",
/// "Mon–Thu" (3 or more in a row), "Mon, Wed".
fn weekly_words(f: [bool; 7]) -> String {
    let n = f.iter().filter(|x| **x).count();
    if n == 7 {
        return "Daily".to_string();
    }
    if f == [true, true, true, true, true, false, false] {
        return "Weekdays".to_string();
    }
    if f == [false, false, false, false, false, true, true] {
        return "Weekends".to_string();
    }
    if n >= 3 {
        // One block in a row (it may wrap past Sunday): where it starts is
        // the day on whose left there is none.
        if let Some(start) = (0..7).find(|i| f[*i] && !f[(i + 6) % 7]) {
            if (0..n).all(|k| f[(start + k) % 7]) {
                return format!("{}–{}", DAYS[start], DAYS[(start + n - 1) % 7]);
            }
        }
    }
    (0..7).filter(|i| f[*i]).map(|i| DAYS[i]).collect::<Vec<_>>().join(", ")
}

/// 1 → "1st", 2 → "2nd", 11 → "11th", 22 → "22nd".
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [a] => a.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// The days of month a monthly/yearly spec fires on (`days_of_month`, or
/// the legacy `day_of_month`), in order. Default the 1st (as the cron).
fn spec_days_of_month(spec: &Value) -> Vec<u32> {
    let mut days: Vec<u32> = spec
        .get("days_of_month")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_u64).filter(|d| (1..=31).contains(d)).map(|d| d as u32).collect())
        .unwrap_or_default();
    if days.is_empty() {
        days = vec![spec.get("day_of_month").and_then(Value::as_u64).filter(|d| (1..=31).contains(d)).unwrap_or(1) as u32];
    }
    days.sort_unstable();
    days.dedup();
    days
}

/// "the 1st", "the 1st and 15th", "the last day", "the first Mon".
fn monthly_words(spec: &Value) -> Option<String> {
    if let Some(o) = spec.get("ordinal").and_then(Value::as_str) {
        let which = match o {
            "first" | "second" | "third" | "fourth" | "last" => o,
            _ => return None,
        };
        let day = spec.get("ordinal_day").and_then(Value::as_str).unwrap_or("day");
        return match day {
            // The cron fires on a fixed day for these (1, 8, 15, 22, L).
            "day" => Some(match which {
                "first" => "the 1st".to_string(),
                "second" => "the 8th".to_string(),
                "third" => "the 15th".to_string(),
                "fourth" => "the 22nd".to_string(),
                _ => "the last day".to_string(),
            }),
            "weekday" if matches!(which, "first" | "last") => Some(format!("the {which} weekday")),
            "weekday" => None,
            d => {
                let flags = day_flags(&[d])?;
                let i = flags.iter().position(|x| *x)?;
                Some(format!("the {which} {}", DAYS[i]))
            }
        };
    }
    let days: Vec<String> = spec_days_of_month(spec).into_iter().map(ordinal).collect();
    Some(format!("the {}", and_list(&days)))
}

/// "Jan 1", "Jan 1 and Jul 1".
fn yearly_words(spec: &Value) -> Option<String> {
    let mut months: Vec<usize> = match spec.get("months").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(Value::as_str).filter_map(month_index).collect(),
        None => vec![],
    };
    if months.is_empty() {
        let m = spec.get("month").and_then(Value::as_u64).unwrap_or(1);
        if !(1..=12).contains(&m) {
            return None;
        }
        months = vec![m as usize - 1];
    }
    months.sort_unstable();
    months.dedup();
    let days = spec_days_of_month(spec);
    let pairs: Vec<String> = months.iter().flat_map(|m| days.iter().map(move |d| format!("{} {d}", MONTHS[*m]))).collect();
    Some(and_list(&pairs))
}

fn month_index(name: &str) -> Option<usize> {
    let k = name.trim().to_ascii_lowercase();
    let k = k.get(..3).unwrap_or(&k);
    MONTHS.iter().position(|m| m.eq_ignore_ascii_case(k))
}

fn capitalised(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) => format!("{}{}", c.to_ascii_uppercase(), cs.as_str()),
        None => String::new(),
    }
}

// ── cron ────────────────────────────────────────────────────────────

/// A 5-field cron in words, or the cron itself, as written, when any field
/// doesn't map.
pub fn cron(expr: &str) -> String {
    let raw = expr.split_whitespace().collect::<Vec<_>>().join(" ");
    cron_words(&raw).unwrap_or(raw)
}

fn cron_words(e: &str) -> Option<String> {
    let f: Vec<&str> = e.split(' ').collect();
    if f.len() != 5 {
        return None;
    }
    let (min, hour, dom, mon, dow) = (f[0], f[1], f[2], f[3], f[4]);
    let star = |s: &str| s == "*";
    // Every N minutes / every hour (at :MM) / every N hours.
    if star(dom) && star(mon) && star(dow) {
        if star(hour) {
            if star(min) {
                return Some(interval(60));
            }
            if let Some(n) = min.strip_prefix("*/").and_then(num) {
                return (1..60).contains(&n).then(|| interval(n as u64 * 60));
            }
            let m = num(min).filter(|m| *m < 60)?;
            return Some(if m == 0 { "Every hour".to_string() } else { format!("Every hour at :{m:02}") });
        }
        if let Some(n) = hour.strip_prefix("*/").and_then(num) {
            return (min == "0" && (1..24).contains(&n)).then(|| interval(n as u64 * 3600));
        }
    }
    // Everything else needs one time of day.
    let (h, m) = (num(hour).filter(|h| *h < 24)?, num(min).filter(|m| *m < 60)?);
    let t = clock_hm(h, m);
    match (star(dom), star(mon), star(dow)) {
        (true, true, true) => Some(format!("Daily {t}")),
        (true, true, false) => Some(format!("{} {t}", weekly_words(cron_days(dow)?))),
        (false, true, true) => {
            let days: Vec<String> = cron_list(dom, 1, 31)?.into_iter().map(ordinal).collect();
            Some(format!("Monthly on the {}, {t}", and_list(&days)))
        }
        (false, false, true) => {
            let days = cron_list(dom, 1, 31)?;
            let months = cron_months(mon)?;
            let pairs: Vec<String> = months.iter().flat_map(|mo| days.iter().map(move |d| format!("{} {d}", MONTHS[*mo]))).collect();
            Some(format!("Yearly on {}, {t}", and_list(&pairs)))
        }
        _ => None,
    }
}

fn num(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten()
}

/// `1,15` / `1-5` / `3` within `lo..=hi`; `None` on steps, names, `L`,
/// `W`, `#` or anything out of range.
fn cron_list(field: &str, lo: u32, hi: u32) -> Option<Vec<u32>> {
    let mut out = vec![];
    for part in field.split(',') {
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b) = (num(a)?, num(b)?);
                if a > b || a < lo || b > hi {
                    return None;
                }
                out.extend(a..=b);
            }
            None => {
                let n = num(part)?;
                if n < lo || n > hi {
                    return None;
                }
                out.push(n);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    (!out.is_empty()).then_some(out)
}

/// Cron weekdays (`1-5`, `MON,WED`, 0 and 7 = Sunday) → Monday-first flags.
fn cron_days(field: &str) -> Option<[bool; 7]> {
    let named = |p: &str| -> Option<u32> {
        num(p).or_else(|| DAYS.iter().position(|d| d.eq_ignore_ascii_case(p)).map(|i| (i as u32 + 1) % 7))
    };
    let mut f = [false; 7];
    for part in field.split(',') {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (named(a)?, named(b)?),
            None => {
                let n = named(part)?;
                (n, n)
            }
        };
        if a > 7 || b > 7 || a > b {
            return None;
        }
        for d in a..=b {
            // cron 0/7 = Sunday, 1 = Monday → Monday-first index.
            f[((d + 6) % 7) as usize] = true;
        }
    }
    Some(f)
}

/// Cron months (`1`, `1,7`, `JAN`) → 0-based month indexes.
fn cron_months(field: &str) -> Option<Vec<usize>> {
    let mut out = vec![];
    for part in field.split(',') {
        if part.contains('-') {
            let ns = cron_list(part, 1, 12)?;
            out.extend(ns.into_iter().map(|n| n as usize - 1));
            continue;
        }
        let i = match num(part) {
            Some(n) if (1..=12).contains(&n) => n as usize - 1,
            Some(_) => return None,
            None => MONTHS.iter().position(|m| m.eq_ignore_ascii_case(part))?,
        };
        out.push(i);
    }
    out.sort_unstable();
    out.dedup();
    Some(out)
}

#[cfg(test)]
#[path = "schedule_text_tests.rs"]
mod tests;
