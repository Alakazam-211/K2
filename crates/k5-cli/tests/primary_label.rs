//! The workspace's canonical session is called Primary (Sessions in the
//! Thread S7b): the bash CLI and this port say it in the same words, and no
//! text for a person or an agent goes back to "main chat" / "main session" /
//! "pinned chat". Routes, flags, codes and JSON keys keep their names.

use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read(rel: &str) -> String {
    let p = root().join(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// The old names, as words (any case).
fn old_name(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    ["main chat", "main session", "main thread", "pinned chat", "pinned thread"].iter().any(|n| {
        l.match_indices(n).any(|(at, _)| {
            let word = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
            !l[..at].chars().next_back().is_some_and(word) && !l[at + n.len()..].chars().next().is_some_and(word)
        })
    })
}

/// A line that may keep the old name: help that explains it beside Primary.
fn explains(prev: &str, line: &str) -> bool {
    line.contains("Primary") || prev.contains("Primary")
}

fn files_under(rel: &str, ext: &str, out: &mut Vec<String>) {
    let dir = root().join(rel);
    for e in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let e = e.expect("dir entry");
        let sub = format!("{rel}/{}", e.file_name().to_string_lossy());
        if e.path().is_dir() {
            files_under(&sub, ext, out);
        } else if sub.ends_with(ext) {
            out.push(sub);
        }
    }
}

/// `(file:line, text)` for each line of `rel` that still says the old name.
fn leftovers(rel: &str, text: &str) -> Vec<String> {
    let comment = |l: &str| match rel.rsplit('.').next() {
        Some("sh") => l.starts_with('#'),
        Some("rs") => l.starts_with("//"),
        _ => false,
    };
    let mut prev = "";
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        // An inline test module names things in its own words.
        if rel.ends_with(".rs") && line.starts_with("mod ") && line.contains("tests {") {
            break;
        }
        let t = line.trim_start();
        if !comment(t) && old_name(t) && !explains(prev, t) {
            out.push(format!("{rel}:{}: {}", i + 1, t.chars().take(160).collect::<String>()));
        }
        prev = line;
    }
    out
}

#[test]
fn guard_the_scan_finds_the_old_names() {
    assert_eq!(leftovers("x.sh", "print(\"Moved the pinned chat\")\n").len(), 1);
    assert_eq!(leftovers("x.txt", "Your Main session only\n").len(), 1);
    assert!(leftovers("x.sh", "# the pinned chat\n").is_empty(), "a comment");
    assert!(leftovers("x.txt", "Primary (the pinned chat)\n").is_empty(), "explained beside Primary");
    assert!(leftovers("x.txt", "POST /cli/workspace/ensure-pinned-chat keep-main\n").is_empty(), "a route");
}

#[test]
fn guard_no_cli_or_help_text_says_main_chat_or_pinned_chat() {
    let mut files = Vec::new();
    files_under("cli/src", ".sh", &mut files);
    files_under("cli/src/schema", ".entries", &mut files);
    files_under("cli/text", ".txt", &mut files);
    files_under("crates/k5-cli/src", ".rs", &mut files);
    files.retain(|f| !f.ends_with("/tests.rs") && !f.ends_with("_tests.rs"));
    assert!(files.len() > 200, "the scan saw only {} files", files.len());
    let bad: Vec<String> = files
        .iter()
        .flat_map(|f| leftovers(f, &read(f)))
        // Written by contract-gen from the App API catalog (`thread.ensurePinned`).
        .filter(|l| !l.contains("thread.ensurePinned"))
        .collect();
    assert!(bad.is_empty(), "say Primary:\n{}", bad.join("\n"));
}

#[test]
fn guard_bash_and_the_port_say_primary_in_the_same_words() {
    // (bash part, the port's file, words both print between their slots)
    let rows = [
        ("agent.sh", "agent/harness.rs", "Primary is already on "),
        ("agent.sh", "agent/harness.rs", "(they do not follow Primary)"),
        ("agent.sh", "agent/harness.rs", "s Primary again on "),
        ("agent.sh", "agent/harness.rs", "s Primary from "),
        ("agent.sh", "agent/harness.rs", "s Primary: "),
        ("agent.sh", "agent/harness.rs", "s Primary on "),
        ("agent.sh", "agent/harness.rs", "Heartbeats on Primary, Threads and messages now go to the "),
        ("agent.sh", "agent/harness.rs", "The Thread, heartbeats on Primary and messages carry on in the new chat."),
        ("app-guests.sh", "agent/identity.rs", "Let this agent refresh its Primary"),
        ("app-guests.sh", "agent/identity.rs", "Can refresh its own Primary"),
        ("browser.sh", "thread/transfer.rs", "s Thread waits for the first chat"),
        ("remind.sh", "heartbeat.rs", "NOTE: this schedule lands in the workspace's Primary."),
        ("remind.sh", "heartbeat/read.rs", "now delivers into the workspace"),
        ("remind.sh", "heartbeat/read.rs", "s Primary)"),
        ("remind.sh", "heartbeat/read.rs", "In Primary:     "),
        ("sessions.sh", "sessions.rs", " has no Primary yet (it starts on the next message)."),
        ("sessions.sh", "sessions.rs", "(which Thread Primary shows afterwards)"),
        ("sessions.sh", "sessions/write.rs", " is Primary (asleep). Wake it: "),
        ("sessions.sh", "sessions/write.rs", " Primary is now "),
        ("sessions.sh", "sessions/write.rs", "Thread: Primary kept its Thread."),
        ("sessions.sh", "sessions/write.rs", "Thread: Primary now shows this chat"),
        ("talk-and-workspace.sh", "workspace/verbs/named.rs", "Heartbeats on Primary follow it;"),
    ];
    for (bash, port, words) in rows {
        assert!(read(&format!("cli/src/{bash}")).contains(words), "cli/src/{bash} doesn't say {words:?}");
        let port = format!("crates/k5-cli/src/families/{port}");
        assert!(read(&port).contains(words), "{port} doesn't say {words:?}");
    }
}
