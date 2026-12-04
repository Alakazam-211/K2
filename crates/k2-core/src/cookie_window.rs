//! The window in which a session cookie's pre-0.47.0 plain name still
//! counts over https (edge go-live E5, Kessel Steward ruling 1).
//!
//! From 0.47.0 a session cookie over https is named `__Host-…`. While this
//! window is open, the App session cookies are also set under their plain
//! names (an App on an older server SDK reads only those), and a plain
//! name is read when the request has no `__Host-` one. Every reader and
//! writer asks this one module: the daemon's cookie readers
//! (`routes::http`), the App door and its storage, and both SDKs, which
//! carry [`UNTIL_ISO`] (a test here checks their copies).
//!
//! It ends by itself, with nothing to switch off: it is open while this
//! build's version is before [`CLOSES_AT`] (0.47.2) OR the date is before
//! [`UNTIL_UNIX`], and closed once both have passed: the later of 0.47.2
//! and the date. [`UNTIL_UNIX`] is at least 30 days after 0.47.0: a 0.47.0
//! build's own test fails when fewer than 30 days remain
//! (`a_0_47_0_build_leaves_thirty_days`), so 0.47.0 can't ship with less.

/// The first version in which the window can close (with the date past).
pub const CLOSES_AT: (u64, u64, u64) = (0, 47, 2);

/// The date after which the window can close (with the version reached):
/// 2027-02-01T00:00:00Z.
pub const UNTIL_UNIX: i64 = 1_801_440_000;

/// [`UNTIL_UNIX`] as the SDKs spell it.
pub const UNTIL_ISO: &str = "2027-02-01T00:00:00Z";

/// This build's version (k2-core moves in lockstep with the daemon).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// `major.minor.patch` of a version string; `None` when it doesn't parse
/// (a pre-release suffix on the patch is ignored).
fn parse(version: &str) -> Option<(u64, u64, u64)> {
    let mut it = version.trim().split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    let patch_raw = it.next()?;
    let digits: String = patch_raw.chars().take_while(|c| c.is_ascii_digit()).collect();
    let patch = digits.parse().ok()?;
    Some((major, minor, patch))
}

/// Whether `version` is before [`CLOSES_AT`]. A version that doesn't parse
/// is not (fail closed: then only the date keeps the window open).
pub fn version_before_close(version: &str) -> bool {
    parse(version).is_some_and(|v| v < CLOSES_AT)
}

/// Whether the window is open for a build of `version` at `now_unix`.
pub fn open_at(version: &str, now_unix: i64) -> bool {
    version_before_close(version) || now_unix < UNTIL_UNIX
}

/// Whether the window is open for this build, now.
pub fn open() -> bool {
    open_at(VERSION, now_unix())
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400;

    #[test]
    fn open_until_both_the_version_and_the_date_have_passed() {
        assert!(open_at("0.46.19", UNTIL_UNIX + 400 * DAY), "a version before 0.47.2 keeps it open");
        assert!(open_at("0.47.1", UNTIL_UNIX + DAY));
        assert!(open_at("0.47.2", UNTIL_UNIX - 1), "before the date it stays open");
        assert!(!open_at("0.47.2", UNTIL_UNIX), "0.47.2 on the date: closed");
        assert!(!open_at("0.47.3", UNTIL_UNIX + DAY));
        assert!(!open_at("0.48.0", UNTIL_UNIX + DAY));
        assert!(!open_at("1.0.0", UNTIL_UNIX + DAY));
        assert!(!open_at("0.47.2-rc.1", UNTIL_UNIX), "a pre-release of 0.47.2 counts as 0.47.2");
        assert!(!open_at("not a version", UNTIL_UNIX), "an unreadable version leaves only the date");
        assert!(open_at("not a version", UNTIL_UNIX - 1));
    }

    #[test]
    fn until_iso_is_until_unix() {
        let (date, time) = UNTIL_ISO.split_once('T').expect("ISO date");
        assert_eq!(time, "00:00:00Z");
        let n: Vec<i64> = date.split('-').map(|p| p.parse().expect("number")).collect();
        // Days from 1970-01-01 to the date (proleptic Gregorian).
        let (y, m, d) = (n[0], n[1], n[2]);
        let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
        let era = y2.div_euclid(400);
        let yoe = y2 - era * 400;
        let doy = (153 * m2 + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        assert_eq!((era * 146_097 + doe - 719_468) * DAY, UNTIL_UNIX);
    }

    /// Ruling 1 "in code, not memory": a build at or past 0.47.2 on or
    /// after the date has the window closed, with no constant to flip.
    #[test]
    fn a_build_past_both_ends_has_it_closed() {
        if !version_before_close(VERSION) && now_unix() >= UNTIL_UNIX {
            assert!(!open(), "{VERSION} after {UNTIL_ISO}: the window must be closed");
        }
        if version_before_close(VERSION) {
            assert!(open(), "{VERSION} is before 0.47.2: the window is open");
        }
    }

    /// The date is at least 30 days after 0.47.0: this fails a 0.47.0
    /// build tested with fewer than 30 days left (move [`UNTIL_UNIX`] and
    /// [`UNTIL_ISO`], and the SDKs' copies, later).
    #[test]
    fn a_0_47_0_build_leaves_thirty_days() {
        if parse(VERSION) == Some((0, 47, 0)) {
            assert!(now_unix() + 30 * DAY <= UNTIL_UNIX, "0.47.0 with fewer than 30 days before {UNTIL_ISO}");
        }
    }

    /// Both SDKs carry the same date (they can't read this crate).
    #[test]
    fn the_sdks_carry_the_same_date() {
        let line = format!("LEGACY_COOKIES_UNTIL = '{UNTIL_ISO}'");
        for (name, src) in [
            ("sdk/server/src/client.ts", include_str!("../../../sdk/server/src/client.ts")),
            ("sdk/supabase/src/index.ts", include_str!("../../../sdk/supabase/src/index.ts")),
        ] {
            assert!(src.contains(&line), "{name} must say {line}");
        }
    }
}
