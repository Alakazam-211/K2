//! TOTP (RFC 6238 over RFC 4226 HOTP): HMAC-SHA1, 6 digits, 30-second
//! steps, a window of one step either side. Pure: no clock, no store.
//!
//! [`check`] compares the typed code against all three candidate steps
//! without stopping at a match, each compare constant-time, so how long
//! it takes says nothing about which step (if any) matched. It returns the
//! step that matched; the replay guard (a step must be later than the last
//! accepted one) is [`accept`], and the caller stores the step atomically.

use hmac::{Hmac, Mac};
use sha1::Sha1;
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};

/// Seconds per time step (RFC 6238 default X).
pub const STEP_SECS: u64 = 30;
/// Digits in a code.
pub const DIGITS: usize = 6;
/// Steps accepted either side of the current one.
pub const WINDOW_STEPS: u64 = 1;
/// Seed length: 160 bits, as RFC 4226 §4 recommends for HMAC-SHA1.
pub const SEED_BYTES: usize = 20;

/// Why a code was not accepted. The caller counts every one as a failed
/// sign-in attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// Not exactly [`DIGITS`] ASCII digits (spaces aside).
    Malformed,
    /// No step in the window gives this code.
    Wrong,
    /// The code is right but for a step at or before the last accepted
    /// one (seen before, or older than a code already used).
    Replayed,
}

/// HOTP (RFC 4226 §5.3): the `DIGITS`-digit code for `counter`.
pub fn hotp(seed: &[u8], counter: u64) -> u32 {
    truncated(seed, counter) % 10u32.pow(DIGITS as u32)
}

/// RFC 4226 §5.3 dynamic truncation of HMAC-SHA1(seed, counter): the
/// 31-bit value a code is the last digits of.
pub fn truncated(seed: &[u8], counter: u64) -> u32 {
    // HMAC takes a key of any length; `new_from_slice` can't fail for it.
    let mut mac = match <Hmac<Sha1> as Mac>::new_from_slice(seed) {
        Ok(m) => m,
        Err(_) => unreachable!("HMAC accepts any key length"),
    };
    mac.update(&counter.to_be_bytes());
    let h = mac.finalize().into_bytes();
    let off = (h[19] & 0x0f) as usize;
    (u32::from(h[off] & 0x7f) << 24) | (u32::from(h[off + 1]) << 16) | (u32::from(h[off + 2]) << 8) | u32::from(h[off + 3])
}

/// The time step for unix seconds `now`.
pub fn step_at(now: u64) -> u64 {
    now / STEP_SECS
}

/// The code for step `step`, zero-padded.
pub fn code_for_step(seed: &[u8], step: u64) -> String {
    format!("{:0width$}", hotp(seed, step), width = DIGITS)
}

/// The typed code with ASCII spaces removed, if it is exactly [`DIGITS`]
/// digits.
pub fn normalize(code: &str) -> Option<String> {
    let c: String = code.chars().filter(|ch| !ch.is_ascii_whitespace()).collect();
    (c.len() == DIGITS && c.bytes().all(|b| b.is_ascii_digit())).then_some(c)
}

/// The step in `[now_step - WINDOW, now_step + WINDOW]` whose code equals
/// `code`, or `Wrong` / `Malformed`. Every candidate is computed and
/// compared in constant time; when two steps give the same code the later
/// one is returned (the stricter replay floor).
pub fn check(seed: &[u8], code: &str, now: u64) -> Result<u64, Reject> {
    let code = normalize(code).ok_or(Reject::Malformed)?;
    let now_step = step_at(now);
    let first = now_step.saturating_sub(WINDOW_STEPS);
    let last = now_step + WINDOW_STEPS;
    let mut found = Choice::from(0u8);
    let mut matched: u64 = 0;
    for step in first..=last {
        let expected = code_for_step(seed, step);
        let eq = expected.as_bytes().ct_eq(code.as_bytes());
        matched = u64::conditional_select(&matched, &step, eq);
        found |= eq;
    }
    if bool::from(found) {
        Ok(matched)
    } else {
        Err(Reject::Wrong)
    }
}

/// [`check`], then the replay guard: the matched step must be later than
/// `last_step` (the last accepted step for this factor, if any).
pub fn accept(seed: &[u8], code: &str, now: u64, last_step: Option<u64>) -> Result<u64, Reject> {
    let step = check(seed, code, now)?;
    match last_step {
        Some(prev) if step <= prev => Err(Reject::Replayed),
        _ => Ok(step),
    }
}

/// RFC 4648 base32 (upper case, no padding): the form authenticator apps
/// take a seed in.
pub fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buf: u32 = 0;
    let mut bits = 0u32;
    for &b in bytes {
        buf = (buf << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buf >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buf << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Percent-encoding for an `otpauth://` label or query value: RFC 3986
/// unreserved characters pass, everything else is `%XX` (a space is
/// `%20`, never `+`).
pub fn pct(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The `otpauth://totp/…` URI an authenticator app reads (the Key URI
/// Format): label `issuer:account`, and the same issuer as a parameter.
pub fn otpauth_uri(issuer: &str, account: &str, seed: &[u8]) -> String {
    format!(
        "otpauth://totp/{}:{}?secret={}&issuer={}&algorithm=SHA1&digits={}&period={}",
        pct(issuer),
        pct(account),
        base32(seed),
        pct(issuer),
        DIGITS,
        STEP_SECS
    )
}
