//! T34/T44 (the rule, over explicit homes): the pending flag stops K2 in
//! every shape, and the environment can't remove the stop.

use super::*;
use crate::k5_bridge::peer::CodeCheck;

/// No program passes.
struct NoCode;
impl CodeCheck for NoCode {
    fn satisfies(&self, _: &Path, _: &str) -> Result<bool, String> {
        Ok(false)
    }
}

/// Every program passes.
#[cfg(unix)]
struct AnyCode;
#[cfg(unix)]
impl CodeCheck for AnyCode {
    fn satisfies(&self, _: &Path, _: &str) -> Result<bool, String> {
        Ok(true)
    }
}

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
    assert_eq!(first_check_in(Some(&home), &NoCode, 0), FirstCheck::Go);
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
    let c = first_check_in(Some(&home), &NoCode, 0);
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
        assert!(first_check_in(Some(&home), &NoCode, 0).stops(), "{name}");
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

/// The moved-home facts are `moved`'s (its tests); here only that a
/// confirmed move stops and an ignored marker doesn't.
#[cfg(unix)]
#[test]
fn a_confirmed_move_stops_and_a_stray_marker_doesnt() {
    let home = tmp();
    std::fs::create_dir_all(home.join(".k2")).unwrap();
    std::fs::write(home.join(".k2").join("takeover.json"), br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/opt/k5"}}"#).unwrap();
    assert_eq!(first_check_in(Some(&home), &AnyCode, crate::k5_bridge::moved::own_uid()), FirstCheck::Go, "a marker in K2's own folder");
    let moved = tmp();
    let k5 = moved.join(".k5");
    std::fs::create_dir_all(&k5).unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::os::unix::fs::symlink(&k5, moved.join(".k2")).unwrap();
    std::fs::write(k5.join("takeover.json"), br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/opt/k5"}}"#).unwrap();
    let c = first_check_in(Some(&moved), &AnyCode, crate::k5_bridge::moved::own_uid());
    assert!(matches!(c, FirstCheck::MovedToK5(_)), "{c:?}");
    let c = first_check_in(Some(&moved), &NoCode, crate::k5_bridge::moved::own_uid());
    assert!(matches!(c, FirstCheck::Unconfirmed(_)), "{c:?}");
    assert!(c.line().unwrap().contains("starting nothing"));
}

#[test]
fn no_user_record_means_no_switch() {
    assert_eq!(first_check_in(None, &NoCode, 0), FirstCheck::Go);
}
