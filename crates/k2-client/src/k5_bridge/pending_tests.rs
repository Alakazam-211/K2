//! T34/T44 (the rule, over explicit homes): the pending flag stops K2 in
//! every shape, and the environment can't remove the stop.

use super::*;

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-pending-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn record() -> String {
    r#"{"marker":"k5-takeover-pending","v":1,"startedAt":1764500000,"by":"dev.k5.app","journal":"/Users/x/Library/Application Support/dev.k5.app/takeover-progress.json"}"#.into()
}

#[test]
fn no_flag_no_stop() {
    let home = tmp();
    assert_eq!(pending_in(&home), Pending::No);
    std::fs::create_dir_all(home.join(".k2")).unwrap();
    assert_eq!(pending_in(&home), Pending::No);
    assert_eq!(first_check_in(Some(&home), None, None, "0.46.20"), FirstCheck::Go);
}

#[test]
fn a_good_flag_stops_and_is_read_for_the_screen() {
    let home = tmp();
    std::fs::create_dir_all(home.join(".k2")).unwrap();
    std::fs::write(home.join(".k2").join(PENDING_FILE), record()).unwrap();
    match pending_in(&home) {
        Pending::Yes { record: Some(r), why: None, .. } => {
            assert_eq!(r.by.as_deref(), Some("dev.k5.app"));
            assert!(r.journal.unwrap().ends_with("takeover-progress.json"));
        }
        other => panic!("{other:?}"),
    }
    let c = first_check_in(Some(&home), None, None, "0.46.20");
    assert!(c.stops());
    assert!(c.line().unwrap().contains("starting nothing"));
}

/// Fail closed: every odd shape still counts as pending.
#[test]
fn every_odd_flag_still_stops() {
    type Make = Box<dyn Fn(&Path)>;
    let shapes: Vec<(&str, Make)> = vec![
        ("empty", Box::new(|p: &Path| std::fs::write(p, b"").unwrap())),
        ("garbage", Box::new(|p: &Path| std::fs::write(p, b"\xff\xfe not json").unwrap())),
        ("wrong marker", Box::new(|p: &Path| std::fs::write(p, br#"{"marker":"nope","v":1}"#).unwrap())),
        ("huge", Box::new(|p: &Path| std::fs::write(p, vec![b' '; 10_000]).unwrap())),
        ("folder", Box::new(|p: &Path| std::fs::create_dir(p).unwrap())),
        #[cfg(unix)]
        ("dangling link", Box::new(|p: &Path| std::os::unix::fs::symlink("/nonexistent/flag", p).unwrap())),
    ];
    for (name, make) in shapes {
        let home = tmp();
        std::fs::create_dir_all(home.join(".k2")).unwrap();
        make(&home.join(".k2").join(PENDING_FILE));
        let p = pending_in(&home);
        assert!(p.is_pending(), "{name}: {p:?}");
        assert!(first_check_in(Some(&home), None, None, "0.46.20").stops(), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn an_unreadable_flag_stops() {
    use std::os::unix::fs::PermissionsExt;
    let home = tmp();
    let k2 = home.join(".k2");
    std::fs::create_dir_all(&k2).unwrap();
    std::fs::write(k2.join(PENDING_FILE), record()).unwrap();
    std::fs::set_permissions(k2.join(PENDING_FILE), std::fs::Permissions::from_mode(0o000)).unwrap();
    assert!(pending_in(&home).is_pending());
    std::fs::set_permissions(k2.join(PENDING_FILE), std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_folder_that_cant_be_searched_stops() {
    use std::os::unix::fs::PermissionsExt;
    // As root a mode of 0 doesn't stop a lookup; nothing to prove then.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let home = tmp();
    let k2 = home.join(".k2");
    std::fs::create_dir_all(&k2).unwrap();
    std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(0o000)).unwrap();
    let p = pending_in(&home);
    std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(p.is_pending(), "EACCES counts as pending: {p:?}");
}

/// After the home move the flag sits in ~/.k5, reached through the link;
/// and in ~/.k5 alone when the link is gone.
#[cfg(unix)]
#[test]
fn the_flag_in_the_moved_home_stops() {
    let home = tmp();
    std::fs::create_dir_all(home.join(".k5")).unwrap();
    std::fs::write(home.join(".k5").join(PENDING_FILE), record()).unwrap();
    assert!(pending_in(&home).is_pending(), "no ~/.k2 at all");
    std::os::unix::fs::symlink(home.join(".k5"), home.join(".k2")).unwrap();
    assert!(pending_in(&home).is_pending(), "~/.k2 a link to ~/.k5");
}

/// T44's rule: the stop comes from the real home; a home override can add
/// a stop (a marker there) and never take one away.
#[test]
fn an_override_never_removes_the_stop() {
    let home = tmp();
    std::fs::create_dir_all(home.join(".k2")).unwrap();
    std::fs::write(home.join(".k2").join(PENDING_FILE), record()).unwrap();
    let elsewhere = tmp();
    std::fs::create_dir_all(elsewhere.join(".k2")).unwrap();
    let c = first_check_in(Some(&home), Some(&elsewhere.join(".k2")), None, "0.46.20");
    assert!(matches!(c, FirstCheck::Pending(_)), "{c:?}");
    // And a flag only in the override's home is not this user's switch.
    let clean = tmp();
    std::fs::write(elsewhere.join(".k2").join(PENDING_FILE), record()).unwrap();
    assert_eq!(first_check_in(Some(&clean), Some(&elsewhere.join(".k2")), None, "0.46.20"), FirstCheck::Go);
}

/// The marker in the real home stops too (L3's reader, the real home only).
#[test]
fn the_marker_in_the_real_home_stops() {
    let home = tmp();
    std::fs::create_dir_all(home.join(".k5")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(home.join(".k5"), home.join(".k2")).unwrap();
    std::fs::write(
        home.join(".k5").join("takeover.json"),
        r#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k5-daemon","kind":"macos-app","id":"dev.k5.app"},"byVersion":"0.47.0"}"#,
    )
    .unwrap();
    let c = first_check_in(Some(&home), None, Some(Path::new("/Applications/K2.app/Contents/MacOS/k2")), "0.46.20");
    assert!(matches!(c, FirstCheck::MovedToK5(_)), "{c:?}");
}

#[test]
fn no_user_record_means_no_switch() {
    assert_eq!(first_check_in(None, None, None, "0.46.20"), FirstCheck::Go);
}
