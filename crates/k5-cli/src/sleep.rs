//! A time as the shell's `sleep "$value"` takes it, for the settings the
//! shell sleeps on (`K2_TALK_NAV_SETTLE`, `K2_TALK_ANSWER_SETTLE`,
//! `K2_CI_WAIT_SECS`). K2's ruling: read it as GNU `sleep` does, a number
//! (a fraction too) with `s`, `m`, `h` or `d` after it or nothing, here
//! the plain form of that number only: digits, at most one `.`, one digit
//! at least. Anything else (an exponent, a sign, a space, `inf`, two
//! words) is `None`, and its caller decides.

use std::time::Duration;

/// The time `v` names, or `None`.
pub fn time(v: &str) -> Option<Duration> {
    let (num, mult) = match v.as_bytes().last()? {
        b's' => (&v[..v.len() - 1], 1.0),
        b'm' => (&v[..v.len() - 1], 60.0),
        b'h' => (&v[..v.len() - 1], 3600.0),
        b'd' => (&v[..v.len() - 1], 86400.0),
        _ => (v, 1.0),
    };
    let (whole, frac) = num.split_once('.').unwrap_or((num, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(frac) || (whole.is_empty() && frac.is_empty()) {
        return None;
    }
    let n: f64 = format!("0{whole}.{frac}0").parse().ok()?;
    Duration::try_from_secs_f64(n * mult).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_numbers_and_the_four_units() {
        let s = |x: f64| Some(Duration::from_secs_f64(x));
        assert_eq!(time("10"), s(10.0));
        assert_eq!(time("0.35"), s(0.35));
        assert_eq!(time(".5"), s(0.5));
        assert_eq!(time("1."), s(1.0));
        assert_eq!(time("1m"), s(60.0));
        assert_eq!(time("2s"), s(2.0));
        assert_eq!(time("1.5h"), s(5400.0));
        assert_eq!(time("1d"), s(86400.0));
        for bad in [
            "", ".", "m", "1x", "1mm", "-1", "+1", " 1", "1 ", "1e2", "inf", "0x10", "1.2.3", "1 m",
        ] {
            assert_eq!(time(bad), None, "{bad:?}");
        }
    }
}
