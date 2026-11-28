//! Every row of K2 Design's "Schedule words (scheduleText …)" table
//! (k2-design `jobs-beside-heartbeats/design.md`), one assertion each, plus
//! the edges the rules name.

use super::*;
use crate::jobs::Schedule;

fn hb(frequency: &str, spec: &str) -> String {
    for_heartbeat(frequency, spec)
}

#[test]
fn interval_rows() {
    assert_eq!(interval(300), "Every 5m");
    assert_eq!(interval(3600), "Every hour");
    assert_eq!(interval(7200), "Every 2h");
    assert_eq!(interval(5400), "Every 1h 30m");
    assert_eq!(interval(86_400), "Every day");
    assert_eq!(interval(259_200), "Every 3 days");
    // The same words through a job's `--every` and a heartbeat's hourly.
    assert_eq!(for_job(&Schedule::Every(300)), "Every 5m");
    assert_eq!(for_job(&Schedule::Every(86_400)), "Every day");
    assert_eq!(hb("hourly", r#"{"every_seconds":300}"#), "Every 5m");
    assert_eq!(hb("hourly", r#"{"every_seconds":5400}"#), "Every 1h 30m");
    // Not in the table: seconds still say what fires, never a rounding.
    assert_eq!(interval(90), "Every 1m 30s");
}

#[test]
fn hourly_windows() {
    assert_eq!(hb("hourly", r#"{"every_seconds":300,"start":"01:00","end":"23:00"}"#), "Every 5m, 1 AM–11 PM");
    assert_eq!(hb("hourly", r#"{"every_seconds":300,"start":"00:00","end":"23:59"}"#), "Every 5m", "a whole-day window isn't shown");
    assert_eq!(hb("hourly", r#"{"every_seconds":300}"#), "Every 5m");
    assert_eq!(hb("hourly", "{}"), "Every hour", "a spec-less hourly row is the 1h default");
}

#[test]
fn clock_rows() {
    assert_eq!(hb("daily", r#"{"time":"09:00"}"#), "Daily 9 AM");
    assert_eq!(hb("weekly", r#"{"time":"09:00","days":["mon"]}"#), "Mon 9 AM");
    assert_eq!(hb("weekly", r#"{"time":"07:00","days":["mon","wed"]}"#), "Mon, Wed 7 AM");
    assert_eq!(hb("weekly", r#"{"time":"09:30","days":["mon","tue","wed","thu","fri"]}"#), "Weekdays 9:30 AM");
    assert_eq!(hb("weekly", r#"{"time":"10:00","days":["sat","sun"]}"#), "Weekends 10 AM");
    assert_eq!(hb("weekly", r#"{"time":"09:00","days":["mon","tue","wed","thu","fri","sat","sun"]}"#), "Daily 9 AM");
    assert_eq!(hb("weekly", r#"{"time":"09:00","days":["mon","tue","wed","thu"]}"#), "Mon–Thu 9 AM");
    assert_eq!(hb("monthly", r#"{"time":"09:00","days_of_month":[1]}"#), "Monthly on the 1st, 9 AM");
    assert_eq!(hb("monthly", r#"{"time":"09:00","days_of_month":[1,15]}"#), "Monthly on the 1st and 15th, 9 AM");
    assert_eq!(hb("monthly", r#"{"time":"09:00","days_of_month":[1,10,20]}"#), "Monthly on the 1st, 10th and 20th, 9 AM");
    assert_eq!(hb("monthly", r#"{"time":"09:00","ordinal":"last","ordinal_day":"day"}"#), "Monthly on the last day, 9 AM");
    assert_eq!(hb("yearly", r#"{"time":"09:00","months":["jan"],"days_of_month":[1]}"#), "Yearly on Jan 1, 9 AM");
    assert_eq!(hb("yearly", r#"{"time":"09:00","months":["jan","jul"],"days_of_month":[1]}"#), "Yearly on Jan 1 and Jul 1, 9 AM");
    assert_eq!(hb("daily", r#"{"time":"09:00","start":"08:00","end":"18:00"}"#), "Daily 9 AM, only 8 AM–6 PM");
}

#[test]
fn time_rules() {
    assert_eq!(hb("daily", r#"{"time":"12:00"}"#), "Daily 12 PM", "noon");
    assert_eq!(hb("daily", r#"{"time":"00:00"}"#), "Daily 12 AM", "midnight");
    assert_eq!(hb("daily", r#"{"time":"13:05"}"#), "Daily 1:05 PM");
    assert_eq!(hb("daily", "{}"), "Daily 9 AM", "no time = the cron's 09:00 default");
    // Full and upper-case day names, as older rows store them.
    assert_eq!(hb("weekly", r#"{"time":"09:00","days":["Monday","WEDNESDAY"]}"#), "Mon, Wed 9 AM");
    // A block that wraps past Sunday is still one block.
    assert_eq!(hb("weekly", r#"{"time":"09:00","days":["sat","sun","mon"]}"#), "Sat–Mon 9 AM");
    assert_eq!(hb("weekly", r#"{"time":"09:00","days":["mon","wed","fri"]}"#), "Mon, Wed, Fri 9 AM");
    assert_eq!(hb("monthly", r#"{"time":"09:00","days_of_month":[2,3,11,22]}"#), "Monthly on the 2nd, 3rd, 11th and 22nd, 9 AM");
    assert_eq!(hb("monthly", r#"{"time":"09:00","ordinal":"first","ordinal_day":"mon"}"#), "Monthly on the first Mon, 9 AM");
    // A spec K2 can't read says its frequency, never a guess.
    assert_eq!(hb("daily", r#"{"time":"25:99"}"#), "Daily");
    assert_eq!(hb("daily", "not json"), "Daily", "an unreadable spec says only its frequency");
    assert_eq!(hb("alien", "{}"), "Alien");
}

#[test]
fn cron_rows() {
    let c = |e: &str| for_job(&Schedule::Cron(e.into()));
    assert_eq!(c("*/15 * * * *"), "Every 15m");
    assert_eq!(c("0 * * * *"), "Every hour");
    assert_eq!(c("15 * * * *"), "Every hour at :15");
    assert_eq!(c("0 */2 * * *"), "Every 2h");
    assert_eq!(c("30 9 * * *"), "Daily 9:30 AM");
    assert_eq!(c("0 18 * * 1"), "Mon 6 PM");
    assert_eq!(c("0 9 * * 1-5"), "Weekdays 9 AM");
    assert_eq!(c("0 9 1 * *"), "Monthly on the 1st, 9 AM");
    assert_eq!(c("0 9 1 1 *"), "Yearly on Jan 1, 9 AM");
    // Anything else: the cron itself, as written, whole.
    assert_eq!(c("0 9-17/2 * * 1-5"), "0 9-17/2 * * 1-5");
    assert_eq!(c("0 9,17 * * *"), "0 9,17 * * *", "a list of hours");
    assert_eq!(c("0 0 9 * * *"), "0 0 9 * * *", "a seconds field");
    assert_eq!(c("0 9 L * *"), "0 9 L * *");
    assert_eq!(c("0 9 1W * *"), "0 9 1W * *");
    assert_eq!(c("0 9 * * MON#1"), "0 9 * * MON#1");
    assert_eq!(c("15 */2 * * *"), "15 */2 * * *", "never half-translated");
    assert_eq!(c("0 9 1 * 1"), "0 9 1 * 1", "day of month and weekday together");
}

#[test]
fn cron_edges() {
    let c = |e: &str| for_job(&Schedule::Cron(e.into()));
    assert_eq!(c("* * * * *"), "Every 1m");
    assert_eq!(c("0 9 * * 0"), "Sun 9 AM");
    assert_eq!(c("0 9 * * 7"), "Sun 9 AM");
    assert_eq!(c("0 9 * * MON,WED"), "Mon, Wed 9 AM");
    assert_eq!(c("0 9 * * 6,0"), "Weekends 9 AM");
    assert_eq!(c("0 9 * * 1-4"), "Mon–Thu 9 AM");
    assert_eq!(c("0 9 * * 0-6"), "Daily 9 AM");
    assert_eq!(c("0 9 1,15 * *"), "Monthly on the 1st and 15th, 9 AM");
    assert_eq!(c("0 9 1 1,7 *"), "Yearly on Jan 1 and Jul 1, 9 AM");
    assert_eq!(c("0  9 * *  1-5"), "Weekdays 9 AM", "spaces are one space");
    assert_eq!(c("0 25 * * *"), "0 25 * * *", "out of range stays raw");
}

#[test]
fn wake_when_words() {
    assert_eq!(checks(&interval(300)), "Checks every 5m");
    assert_eq!(checks(&cron("0 9 * * 1-5")), "Checks weekdays 9 AM");
    assert_eq!(checks(&cron("0 18 * * 1")), "Checks Mon 6 PM", "a day name keeps its capital");
    assert_eq!(checks(&cron("0 9 * * 1-4")), "Checks Mon–Thu 9 AM");
    assert_eq!(checks(&cron("0 9 1 * *")), "Checks monthly on the 1st, 9 AM");
    assert_eq!(checks(&cron("0 9-17/2 * * 1-5")), "Checks 0 9-17/2 * * 1-5");
}
