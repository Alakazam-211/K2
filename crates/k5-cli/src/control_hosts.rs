//! The control-host fallback for the command line's own control-plane
//! call: `_k2_control_fallback_on` and `_connect_bases`
//! (`cli/src/connect.sh`), read as the shell reads them.
//!
//! The switch is the `controlHostFallback` key in the shell's
//! `settings.json` ([`crate::airgap::settings_file`]): on only when every
//! such key's value is `true`. No file, no key, `false`, any other value,
//! a key with no value, or a file that can't be read: off. The text is
//! scanned as the shell's `grep -o` / `grep -oE` scan it (the air-gap
//! key's rules, [`crate::airgap`]).
//!
//! With the base the hosted one (`hosts::CONNECT_BASE`, a `/` at its end
//! ignored), its twin under our other zone (`hosts::CONNECT_FALLBACKS`)
//! follows it as `hosts::twins_to_try` allows: a k5.dev twin with the
//! switch on, a k2.dev twin (brand k5's) with no switch until k2.dev's
//! trust ends. The next base is tried only when a call failed to connect
//! (curl's 6, 7, 35 or 60, [`moves_on`]) or answered a redirect
//! ([`is_redirect`], never followed); any other HTTP answer is the answer.

use std::path::Path;

/// The key, with its quotes.
const KEY: &[u8] = b"\"controlHostFallback\"";

fn space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn keys(body: &[u8]) -> usize {
    let (mut n, mut i) = (0, 0);
    while i + KEY.len() <= body.len() {
        if body[i..].starts_with(KEY) {
            n += 1;
            i += KEY.len();
        } else {
            i += 1;
        }
    }
    n
}

fn value_at(body: &[u8], i: usize) -> Option<(&[u8], usize)> {
    if !body[i..].starts_with(KEY) {
        return None;
    }
    let mut j = i + KEY.len();
    while j < body.len() && space(body[j]) {
        j += 1;
    }
    if body.get(j) != Some(&b':') {
        return None;
    }
    j += 1;
    while j < body.len() && space(body[j]) {
        j += 1;
    }
    let start = j;
    while j < body.len() && !space(body[j]) && body[j] != b',' && body[j] != b'}' {
        j += 1;
    }
    Some((&body[start..j], j))
}

fn values(body: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < body.len() {
        match value_at(body, i) {
            Some((v, end)) => {
                out.push(v);
                i = end;
            }
            None => i += 1,
        }
    }
    while out.last().is_some_and(|v| v.is_empty()) {
        out.pop();
    }
    out
}

/// The settings text (newlines and carriage returns dropped) says the
/// switch is on.
pub fn settings_on(body: &[u8]) -> bool {
    let keys = keys(body);
    if keys == 0 {
        return false;
    }
    let vals = values(body);
    !vals.is_empty() && vals.len() == keys && vals.iter().all(|v| *v == b"true")
}

/// The settings file at `file` says the switch is on.
pub fn file_on(file: &Path) -> bool {
    if !file.is_file() {
        return false;
    }
    let Ok(bytes) = std::fs::read(file) else {
        return false;
    };
    let body: Vec<u8> = bytes.into_iter().filter(|b| !matches!(b, b'\n' | b'\r' | 0)).collect();
    settings_on(&body)
}

/// The bases to try, in order: `base`, then, when `base` is the hosted
/// one, its twin under our other zone as `hosts::twins_to_try` allows (a
/// k5.dev twin when `on`; a k2.dev twin, brand k5's, with no switch until
/// k2.dev's trust ends).
pub fn bases(base: &str, on: bool) -> Vec<String> {
    bases_at(base, on, k2_client::hosts::unix_now())
}

/// [`bases`] as of `now_unix`.
pub fn bases_at(base: &str, on: bool, now_unix: i64) -> Vec<String> {
    k2_client::hosts::in_order_at(base, k2_client::hosts::CONNECT_BASE, k2_client::hosts::CONNECT_FALLBACKS, on, now_unix)
}

/// An HTTP status that is a redirect: never followed; the next base is
/// tried, as after a failed connect (`_connect_curl`'s `3??`).
pub fn is_redirect(status: u16) -> bool {
    (300..400).contains(&status)
}

/// The curl exit codes that mean the call never connected: the name
/// (6), the connect (7), the TLS handshake (35, 60). Only these move on.
pub fn moves_on(curl: i32) -> bool {
    matches!(curl, 6 | 7 | 35 | 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(s: &str) -> bool {
        let body: Vec<u8> = s.bytes().filter(|b| !matches!(b, b'\n' | b'\r')).collect();
        settings_on(&body)
    }

    /// The shell's rows (tests/cli/connect_control_fallback.sh), read the
    /// same way.
    #[test]
    fn the_switch_reads_as_the_shell_reads_it() {
        for off in [
            "",
            "{}",
            r#"{"controlHostFallback": false}"#,
            r#"{"controlHostFallback": "true"}"#,
            r#"{"controlHostFallback": 1}"#,
            r#"{"a":{"controlHostFallback":true},"controlHostFallback":false}"#,
            r#"{"controlHostFallback":}"#,
            r#"{"controlHostFallback"}"#,
        ] {
            assert!(!on(off), "{off}");
        }
        for yes in [r#"{"controlHostFallback": true}"#, "{\n  \"airgap\": false,\n  \"controlHostFallback\": true\n}"] {
            assert!(on(yes), "{yes}");
        }
    }

    #[test]
    fn no_file_is_off() {
        assert!(!file_on(Path::new("/nonexistent/k5-control-hosts/settings.json")));
    }

    #[test]
    fn the_bases_follow_the_brand_and_the_switch() {
        // A fixed day before k2.dev's trust ends, never today's clock; and
        // the day it ends, when no k2.dev twin is left.
        const BEFORE: i64 = k2_client::hosts::K2_DEV_TRUST_ENDS_UNIX - 1;
        const END: i64 = k2_client::hosts::K2_DEV_TRUST_ENDS_UNIX;
        if k2_client::brand::BRAND_ID == "k5" {
            assert_eq!(bases_at("https://connect.k5.dev", false, END), ["https://connect.k5.dev"]);
        }
        if k2_client::brand::BRAND_ID == "k2" {
            assert_eq!(bases_at("https://connect.k2.dev", false, BEFORE), ["https://connect.k2.dev"]);
            assert_eq!(bases_at("https://connect.k2.dev", true, BEFORE), ["https://connect.k2.dev", "https://connect.k5.dev"]);
            assert_eq!(bases_at("https://connect.k2.dev/", true, BEFORE), ["https://connect.k2.dev/", "https://connect.k5.dev"]);
        }
        if k2_client::brand::BRAND_ID == "k5" {
            assert_eq!(bases_at("https://connect.k5.dev", false, BEFORE), ["https://connect.k5.dev", "https://connect.k2.dev"]);
            assert_eq!(bases_at("https://connect.k5.dev/", true, BEFORE), ["https://connect.k5.dev/", "https://connect.k2.dev"]);
            assert_eq!(bases_at("https://connect.k2.dev", true, BEFORE), ["https://connect.k2.dev"], "not the hosted base: alone");
        }
        assert_eq!(bases_at("https://staging.example", true, BEFORE), ["https://staging.example"]);
        assert_eq!(bases_at("http://127.0.0.1:9", true, BEFORE), ["http://127.0.0.1:9"]);
        assert!(is_redirect(301) && is_redirect(308) && !is_redirect(200) && !is_redirect(404));
    }

    #[test]
    fn only_a_failed_connect_moves_on() {
        for c in [6, 7, 35, 60] {
            assert!(moves_on(c), "{c}");
        }
        for c in [0, 1, 22, 28, 52, 56, 75, 76] {
            assert!(!moves_on(c), "{c}");
        }
    }
}
