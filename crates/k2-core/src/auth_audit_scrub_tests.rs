use super::*;

const U: &str = UNKNOWN_USERNAME;

const PASTED: &str = "Tr0ub4dor&3-pasted-password";

/// A pre-0.46.20 line, as that writer rendered it (user as typed).
fn old_line(event: &str, user: &str, outcome: &str) -> String {
    serde_json::json!({
        "ts": "2026-11-01T10:00:00.000Z",
        "event": event,
        "user": user,
        "outcome": outcome,
        "ingress": "lan",
        "ip": "198.51.100.7",
        "client": "web",
    })
    .to_string()
}

fn write(path: &std::path::Path, lines: &[String]) {
    std::fs::create_dir_all(path.parent().expect("dir")).expect("mkdir");
    std::fs::write(path, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).expect("write log");
}

#[test]
fn old_typed_names_that_are_no_account_become_unknown_once() {
    let _home = crate::test_env::TempHome::new();
    crate::connect_users::add_user("liveone", "password123").expect("add");
    let rotated = vec![
        old_line("login", PASTED, "bad_creds"),
        old_line("login", "gonebutreal", "ok"),
        old_line("login", "gonebutreal", "bad_creds"),
        old_line("remove-user", "removedone", "ok"),
    ];
    let live = vec![
        old_line("login", "LiveOne", "bad_creds"),
        old_line("login", "removedone", "locked"),
        old_line("device-password-ticket", "nobody here", "bad_creds"),
        old_line("login", PASTED, "rate_limited"),
        old_line("set-password", "neverlogin", "ok"),
        old_line("login", "", "bad_creds"),
    ];
    write(&auth_audit::rotated_path(), &rotated);
    write(&auth_audit::path(), &live);

    let done = scrub_once().expect("scrub").expect("it runs the first time");
    assert_eq!(done.rewritten, 3, "{done:?}");
    assert_eq!(done.files, vec!["auth-audit.jsonl.1".to_string(), "auth-audit.jsonl".to_string()]);

    let old_text = std::fs::read_to_string(auth_audit::rotated_path()).expect("rotated");
    let new_text = std::fs::read_to_string(auth_audit::path()).expect("live");
    assert!(!old_text.contains(PASTED) && !new_text.contains(PASTED), "the pasted password is gone");
    let users = |t: &str| t.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).expect("json")["user"].as_str().expect("user").to_string()).collect::<Vec<_>>();
    assert_eq!(users(&old_text), [U, "gonebutreal", "gonebutreal", "removedone"], "former accounts stay");
    // The live file: its six old lines, then the declared rewrite.
    let live_users = users(&new_text);
    assert_eq!(&live_users[..6], ["LiveOne", "removedone", U, U, "neverlogin", ""]);
    // Untouched lines keep their exact bytes; the rest keep every other field.
    assert_eq!(old_text.lines().nth(1), Some(rotated[1].as_str()));
    assert_eq!(new_text.lines().next(), Some(live[0].as_str()));
    let changed: serde_json::Value = serde_json::from_str(new_text.lines().nth(2).expect("line 3")).expect("json");
    assert_eq!(changed["ts"], "2026-11-01T10:00:00.000Z");
    assert_eq!(changed["outcome"], "bad_creds");
    assert_eq!(changed["ip"], "198.51.100.7");
    // The declared line says what was done.
    assert_eq!(live_users.len(), 7);
    let declared: serde_json::Value = serde_json::from_str(new_text.lines().last().expect("last")).expect("json");
    assert_eq!(declared["event"], REWRITE_EVENT);
    assert_eq!(declared["detail"]["rewritten"], 3);
    assert_eq!(declared["detail"]["to"], U);
    // Owner-only, like the log always is.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [auth_audit::path(), auth_audit::rotated_path()] {
            assert_eq!(std::fs::metadata(&p).expect("meta").permissions().mode() & 0o777, 0o600, "{}", p.display());
        }
    }

    // Once only: a later line with a made-up name stays as written (the
    // writer already records unknown_username; this proves the scrub never reruns).
    assert!(marker_path().exists());
    std::fs::write(auth_audit::path(), format!("{}{}\n", new_text, old_line("login", "later-typed", "bad_creds"))).expect("append");
    assert_eq!(scrub_once().expect("second run"), None);
    assert!(std::fs::read_to_string(auth_audit::path()).expect("live").contains("later-typed"));
}

#[test]
fn no_log_still_marks_it_done_and_writes_no_declared_line() {
    let _home = crate::test_env::TempHome::new();
    let done = scrub_once().expect("scrub").expect("first run");
    assert_eq!(done, Scrubbed { rewritten: 0, files: Vec::new() });
    assert!(marker_path().exists());
    assert!(!auth_audit::path().exists(), "nothing to declare, nothing written");
}
