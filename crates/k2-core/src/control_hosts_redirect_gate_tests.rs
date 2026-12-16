//! The redirect gate: every reqwest client built in k2-core and k2-daemon
//! (outside tests) says what it does with a redirect (`.redirect(…)` in its
//! builder: `control_hosts::refuse_redirects()` for our control endpoints
//! and anything carrying a K2 credential, `Policy::none()` where the caller
//! reads the 3xx itself, `control_hosts::same_host_redirects()` for a
//! credential sent to a vendor that isn't ours), or is listed below with
//! why it may follow one.
//! A new client that names no policy, or one more in a listed file, fails
//! here: our tokens never ride a redirect by default.
//!
//! `Client::new()` has the default policy (up to 10 redirects), so it
//! counts as naming none.

use std::path::{Path, PathBuf};

/// Files whose clients may follow redirects, how many such clients each
/// holds, and why. A count only ever falls: fix a client by giving it a
/// policy, then lower its row.
const MAY_FOLLOW: &[(&str, usize, &str)] = &[
    ("crates/k2-core/src/app_templates/store.rs", 1, "public template downloads (release hosts redirect to storage)"),
    ("crates/k2-core/src/push/mod.rs", 2, "a person's own webhook and ntfy targets (their URLs, no K2 credential)"),
    ("crates/k2-core/src/sim/android/sdk.rs", 1, "Android SDK downloads from Google (redirects to storage)"),
    ("crates/k2-daemon/src/apps/compat/drill_http.rs", 1, "a local drill against the App's own server"),
    ("crates/k2-daemon/src/apps/engine_install.rs", 1, "release downloads, checked by signature"),
    ("crates/k2-daemon/src/apps/podman_install.rs", 1, "release downloads, checked by signature"),
    ("crates/k2-daemon/src/compute_admin.rs", 1, "k2-node release downloads, checked by signature"),
    ("crates/k2-daemon/src/mail/doctor.rs", 1, "mail probes of the person's own domain"),
    ("crates/k2-daemon/src/mail/jmap.rs", 1, "the box's own mail server"),
    ("crates/k2-daemon/src/mail/preflight.rs", 1, "mail probes of the person's own domain"),
    ("crates/k2-daemon/src/mail/sysops.rs", 1, "mail server release downloads"),
    ("crates/k2-daemon/src/root_helper/heal.rs", 1, "root helper release downloads, checked by signature"),
    ("crates/k2-daemon/src/token_usage_scan.rs", 1, "the public model price list (no credential)"),
    ("crates/k2-daemon/src/voice/bff.rs", 2, "the box's own voice server over loopback http"),
    ("src-tauri/src/commands/connection.rs", 1, "the /boot-status reachability probe (no credential)"),
    ("src-tauri/src/commands/updater.rs", 1, "app update downloads, checked by signature"),
    ("src-tauri/src/lib.rs", 1, "the local daemon's /boot-status over loopback (no credential)"),
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())).flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n == "tests") {
                continue;
            }
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            out.push(p);
        }
    }
}

/// `{` less `}` on a line, outside string and char literals and `//`
/// comments (a skipped test block ends where its braces balance). Strings
/// are read on one line: `"…"` with `\` escapes, `r"…"` / `r#"…"#`, and the
/// char literals `'{'` / `'}'`.
fn braces(line: &str) -> i64 {
    let b = line.as_bytes();
    let (mut i, mut n) = (0usize, 0i64);
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => break,
            b'r' if (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_'))
                && matches!(b.get(i + 1), Some(b'"') | Some(b'#')) =>
            {
                let mut j = i + 1;
                let mut hashes = 0;
                while b.get(j) == Some(&b'#') {
                    hashes += 1;
                    j += 1;
                }
                if b.get(j) != Some(&b'"') {
                    i += 1;
                    continue;
                }
                let close: Vec<u8> = std::iter::once(b'"').chain(std::iter::repeat_n(b'#', hashes)).collect();
                j += 1;
                while j < b.len() && !b[j..].starts_with(&close) {
                    j += 1;
                }
                i = j + close.len();
            }
            b'"' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'"' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                i = j + 1;
            }
            b'\'' if matches!(b.get(i + 1), Some(b'{') | Some(b'}')) && b.get(i + 2) == Some(&b'\'') => i += 3,
            b'{' => {
                n += 1;
                i += 1;
            }
            b'}' => {
                n -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    n
}

/// Whether `line` calls `what` as a whole name (`reqwest::Client::new()`,
/// never `HttpClient::new()`).
fn calls(line: &str, what: &str) -> bool {
    line.match_indices(what).any(|(i, _)| {
        line[..i].chars().next_back().is_none_or(|c| !(c.is_ascii_alphanumeric() || c == '_'))
    })
}

/// Clients in `text` that name no redirect policy: each `Client::new()`,
/// and each `Client::builder()` whose chain reaches `.build()` with no
/// `.redirect(` (looked for over the next 25 lines). An inline
/// `#[cfg(test)] mod … {` block is skipped to its closing brace (braces
/// counted), and the code after it is counted again; `//` lines are not.
pub(super) fn unpoliced(text: &str) -> usize {
    let lines: Vec<&str> = text.lines().collect();
    let mut n = 0;
    let mut skip_depth: Option<i64> = None;
    for (i, raw) in lines.iter().enumerate() {
        let l = raw.trim();
        if let Some(depth) = skip_depth.as_mut() {
            *depth += braces(raw);
            if *depth <= 0 {
                skip_depth = None;
            }
            continue;
        }
        if l == "#[cfg(test)]" && lines.get(i + 1).is_some_and(|m| m.trim().ends_with('{') && m.trim().contains("mod ")) {
            // The attribute line; the block opens on the next line.
            skip_depth = Some(0);
            continue;
        }
        if l.starts_with("//") {
            continue;
        }
        if calls(raw, "Client::new()") {
            n += 1;
        } else if calls(raw, "Client::builder()") {
            let mut policed = false;
            for later in lines.iter().skip(i).take(25) {
                if later.contains(".redirect(") {
                    policed = true;
                    break;
                }
                if later.contains(".build()") {
                    break;
                }
            }
            if !policed {
                n += 1;
            }
        }
    }
    n
}

#[test]
fn every_reqwest_client_names_its_redirect_policy_or_is_listed() {
    let root = repo();
    let mut files = Vec::new();
    for c in ["crates/k2-core/src", "crates/k2-daemon/src", "src-tauri/src"] {
        rust_files(&root.join(c), &mut files);
    }
    let mut problems = Vec::new();
    let mut seen = Vec::new();
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()));
        if !text.contains("reqwest") {
            continue;
        }
        let rel = p.strip_prefix(&root).expect("under the repo").to_string_lossy().replace('\\', "/");
        let n = unpoliced(&text);
        let allowed = MAY_FOLLOW.iter().find(|(f, _, _)| *f == rel).map_or(0, |(_, k, _)| *k);
        if n > allowed {
            problems.push(format!(
                "{rel}: {n} reqwest client(s) name no redirect policy ({allowed} listed): add .redirect(crate::control_hosts::refuse_redirects()) (or Policy::none() where the 3xx is read), or list it in MAY_FOLLOW with why"
            ));
        }
        if n < allowed {
            problems.push(format!("{rel}: {n} client(s) follow redirects, {allowed} listed: lower its MAY_FOLLOW row"));
        }
        if n > 0 {
            seen.push(rel);
        }
    }
    for (f, _, _) in MAY_FOLLOW {
        if !seen.iter().any(|s| s == f) {
            problems.push(format!("{f}: listed in MAY_FOLLOW but has no client that follows redirects: drop the row"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The scanner itself: a builder with a policy is fine, one without is
/// counted, `Client::new()` is counted, tests and comments are not.
#[test]
fn the_scanner_counts_what_it_should() {
    let policed = "let c = reqwest::blocking::Client::builder()\n    .timeout(t)\n    .redirect(crate::control_hosts::refuse_redirects())\n    .build();\n";
    assert_eq!(unpoliced(policed), 0);
    let open = "let c = reqwest::blocking::Client::builder()\n    .timeout(t)\n    .build();\n";
    assert_eq!(unpoliced(open), 1);
    assert_eq!(unpoliced("let c = reqwest::blocking::Client::new();\n"), 1);
    assert_eq!(unpoliced("// reqwest::blocking::Client::new()\n"), 0);
    assert_eq!(unpoliced("let c = HttpClient::new();\n"), 0, "another type's new()");
    let test_mod = "fn a() {}\n#[cfg(test)]\nmod tests {\n    fn b() { reqwest::blocking::Client::new(); }\n}\n";
    assert_eq!(unpoliced(test_mod), 0);
    // The code after a test module is counted again.
    let after = "#[cfg(test)]\nmod fake {\n    fn b() {\n        reqwest::blocking::Client::new();\n    }\n}\n\nfn real() {\n    let c = reqwest::blocking::Client::builder()\n        .build();\n}\n";
    assert_eq!(unpoliced(after), 1);
    // Braces and `//` inside strings never end a test block early.
    let strings = "#[cfg(test)]\nmod t {\n    fn a() {\n        for u in [\"http://x\", \"{\"] {\n            let _ = r#\"{\"a\": 1\"#;\n            let _ = '{';\n            reqwest::blocking::Client::new();\n        }\n    }\n}\n";
    assert_eq!(unpoliced(strings), 0);
    assert_eq!(braces("let x = \"{\"; // }"), 0);
    assert_eq!(braces("fn a() { // }"), 1);
    assert_eq!(braces("let s = r#\"}}\"#; {"), 1);
}
