//! The handoff file: the reading rules, the place (T66) and the wording.

use super::*;

const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn uid() -> u32 {
    crate::k5_bridge::moved::own_uid()
}

/// A fresh folder for one test. On Unix the handoff folder made inside it
/// is set to 0700 below; on Windows nothing makes the system temp folder
/// private (a runner may share TEMP), so the folder is made in this user's
/// Local AppData, whose access list is this user's, SYSTEM and
/// Administrators.
fn tmp() -> PathBuf {
    #[cfg(windows)]
    let base = dirs::data_local_dir().expect("Local AppData");
    #[cfg(not(windows))]
    let base = std::env::temp_dir();
    let d = base.join(format!("k5-handoff-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A private folder holding `body` as the handoff file.
fn written(body: &[u8]) -> PathBuf {
    let d = tmp().join(K5_JOURNAL_DIR);
    std::fs::create_dir_all(&d).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let p = d.join(HANDOFF_FILE);
    std::fs::write(&p, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    p
}

fn body(state: &str, sha: &str) -> Vec<u8> {
    format!(r#"{{"v":1,"session_sha":"{sha}","state":"{state}"}}"#).into_bytes()
}

#[test]
fn reads_each_state() {
    for (s, want) in [("serving", State::Serving), ("aborted", State::Aborted), ("committed", State::Committed)] {
        assert_eq!(read_at(&written(&body(s, SHA)), uid()), Handoff::Present { state: want, session_sha: SHA.into() });
    }
    assert!(matches!(read_at(&written(&body("done", SHA)), uid()), Handoff::Unreadable(_)));
    assert!(matches!(read_at(&written(&body("serving", "xyz")), uid()), Handoff::Unreadable(_)));
    assert!(matches!(read_at(&written(br#"{"v":2,"session_sha":"","state":"serving"}"#), uid()), Handoff::Unreadable(_)));
    assert!(matches!(read_at(&written(b"\x00"), uid()), Handoff::Unreadable(_)));
    let missing = tmp().join(K5_JOURNAL_DIR).join(HANDOFF_FILE);
    assert_eq!(read_at(&missing, uid()), Handoff::Absent);
}

#[cfg(unix)]
#[test]
fn the_reading_rules_count_anything_odd_as_no_file() {
    use std::os::unix::fs::PermissionsExt;
    // A link to a good file.
    let good = written(&body("serving", SHA));
    let d = good.parent().unwrap().to_path_buf();
    let other = d.join("real.json");
    std::fs::rename(&good, &other).unwrap();
    std::os::unix::fs::symlink(&other, &good).unwrap();
    assert_eq!(read_at(&good, uid()), Handoff::Absent);
    // Too large.
    let mut big = body("serving", SHA);
    big.resize(MAX_BYTES as usize + 1, b' ');
    assert_eq!(read_at(&written(&big), uid()), Handoff::Absent);
    // A file others can write.
    let p = written(&body("serving", SHA));
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o622)).unwrap();
    assert_eq!(read_at(&p, uid()), Handoff::Absent);
    // A folder others can write.
    let p = written(&body("serving", SHA));
    std::fs::set_permissions(p.parent().unwrap(), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(read_at(&p, uid()), Handoff::Absent);
    // Another user's (as this test sees it: a uid that isn't ours).
    let p = written(&body("serving", SHA));
    assert_eq!(read_at(&p, uid().wrapping_add(1)), Handoff::Absent);
    // A folder that is a link.
    let p = written(&body("serving", SHA));
    let real_dir = p.parent().unwrap().to_path_buf();
    let link_dir = tmp().join(K5_JOURNAL_DIR);
    std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
    assert_eq!(read_at(&link_dir.join(HANDOFF_FILE), uid()), Handoff::Absent);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_place_is_k5s_journal_folder() {
    let h = Path::new("/Users/p");
    assert_eq!(handoff_path(h).unwrap(), PathBuf::from("/Users/p/Library/Application Support/dev.k5.app/k2-handoff.json"));
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn linux_place_is_k5s_state_folder() {
    let h = Path::new("/home/p");
    assert_eq!(handoff_path(h).unwrap(), PathBuf::from("/home/p/.local/state/dev.k5.app/k2-handoff.json"));
}

const CHILD: &str = "K2_TEST_HANDOFF_PLACE_CHILD";

/// Prints the place when run as the child of T66 below.
#[test]
fn print_handoff_place_for_the_parent() {
    if std::env::var_os(CHILD).is_some() {
        let home = crate::k5_bridge::real_home::real_user_home();
        println!("HANDOFF_AT={:?}", home.as_deref().and_then(handoff_path));
    }
}

/// T66: with `XDG_STATE_HOME`, `XDG_DATA_HOME` and `HOME` pointed
/// elsewhere, K2 still reads K5's folder in the user record's home.
#[cfg(unix)]
#[test]
fn t66_the_place_ignores_the_environment() {
    let home = crate::k5_bridge::real_home::real_user_home();
    let here = format!("HANDOFF_AT={:?}", home.as_deref().and_then(handoff_path));
    let out = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "k5_bridge::handoff::tests::print_handoff_place_for_the_parent", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env("HOME", "/tmp/not-the-home")
        .env("XDG_STATE_HOME", "/tmp/not-the-home/state")
        .env("XDG_DATA_HOME", "/tmp/not-the-home/data")
        .env("XDG_CONFIG_HOME", "/tmp/not-the-home/config")
        .output()
        .expect("run the child");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    let line = text.lines().find_map(|l| l.find("HANDOFF_AT=").map(|i| &l[i..])).unwrap_or_else(|| panic!("no line in {text}"));
    assert_eq!(line, here);
    assert!(!line.contains("not-the-home"), "{line}");
}

fn record(sha: Option<&str>) -> Result<Option<ServeRecord>, String> {
    Ok(Some(ServeRecord { v: 1, frozen_session_sha256: sha.map(str::to_string), ..Default::default() }))
}

#[test]
fn serving_for_k2s_own_serve_is_mid_switch() {
    let serving = Handoff::Present { state: State::Serving, session_sha: SHA.into() };
    assert_eq!(wording(&record(Some(SHA)), &serving), Wording::MidSwitch);
    assert_eq!(wording(&record(Some(&SHA.to_ascii_uppercase())), &serving), Wording::MidSwitch);
    // The serve record deleted or unreadable while the file exists: row 4.
    assert_eq!(wording(&Ok(None), &serving), Wording::MidSwitch);
    assert_eq!(wording(&Err("malformed".into()), &serving), Wording::MidSwitch);
    // Another serve's file counts as unreadable.
    assert_eq!(wording(&record(Some(&"b".repeat(64))), &serving), Wording::Plain);
    for h in [
        Handoff::Absent,
        Handoff::Unreadable("x".into()),
        Handoff::Present { state: State::Aborted, session_sha: SHA.into() },
        Handoff::Present { state: State::Committed, session_sha: SHA.into() },
    ] {
        assert_eq!(wording(&record(Some(SHA)), &h), Wording::Plain, "{h:?}");
    }
}
