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
//! With the switch on and the base the hosted one
//! (`hosts::CONNECT_BASE`, a `/` at its end ignored), the k5 twin
//! (`hosts::CONNECT_FALLBACKS`) follows it. The next base is tried only
//! when a call failed to connect: curl's 6, 7, 35 or 60
//! ([`moves_on`]); any HTTP answer is the answer.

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

/// The bases to try, in order: `base`, then its k5 twin when `on` and
/// `base` is the hosted one.
pub fn bases(base: &str, on: bool) -> Vec<String> {
    let mut out = vec![base.to_string()];
    if on && base.strip_suffix('/').unwrap_or(base) == k2_client::hosts::CONNECT_BASE {
        out.extend(k2_client::hosts::CONNECT_FALLBACKS.iter().map(|b| b.to_string()));
    }
    out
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
    fn the_bases_are_k2_then_k5_only_with_the_switch_on() {
        assert_eq!(bases("https://connect.k2.dev", false), ["https://connect.k2.dev"]);
        assert_eq!(bases("https://connect.k2.dev", true), ["https://connect.k2.dev", "https://connect.k5.dev"]);
        assert_eq!(bases("https://connect.k2.dev/", true), ["https://connect.k2.dev/", "https://connect.k5.dev"]);
        assert_eq!(bases("https://staging.example", true), ["https://staging.example"]);
        assert_eq!(bases("http://127.0.0.1:9", true), ["http://127.0.0.1:9"]);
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
