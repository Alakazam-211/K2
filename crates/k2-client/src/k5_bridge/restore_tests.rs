//! T37, T47, T47b (the decision): Restore only when nothing of K5's holds
//! a key; K5 finishing when it holds the lock; Download K5 when it's gone.

use super::*;
use crate::k5_bridge::keychain::MemKeychain;

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-restore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn stranded_home() -> PathBuf {
    let home = tmp();
    std::fs::create_dir_all(home.join(".k2")).unwrap();
    // A corrupt flag and no journal: Restore is still decided from facts.
    std::fs::write(home.join(".k2").join(crate::k5_bridge::pending::PENDING_FILE), b"\x00garbage").unwrap();
    home
}

fn restore_offered(o: &Offer) -> bool {
    matches!(o, Offer::Interrupted { restore: true, .. })
}

#[test]
fn t47_restore_when_the_facts_hold_even_with_an_unreadable_flag() {
    let home = stranded_home();
    let kc = MemKeychain::new();
    let f = facts(&home, &kc);
    assert_eq!(f.marker, Ok(false));
    assert_eq!(f.lock_held, Ok(false));
    assert_eq!(f.k2_real_folder, Ok(true));
    assert_eq!(f.k5_vault_items, Ok(0));
    let o = offer(&f, true);
    assert!(restore_offered(&o), "{o:?}");
    // The attribute check reads accounts only: a K5 item of any account
    // blocks it.
    for account in ["kek", "kek.next", "anchor", "k2-retire", "anything"] {
        let kc = MemKeychain::new();
        kc.put_foreign(K5_VAULT_SERVICE, account, b"x");
        let o = offer(&facts(&home, &kc), true);
        assert!(!restore_offered(&o), "{account}: {o:?}");
    }
}

#[cfg(unix)]
#[test]
fn t47_no_restore_after_the_home_move_or_with_a_marker() {
    let kc = MemKeychain::new();
    // ~/.k2 a link: the home move began.
    {
        let home = tmp();
        std::fs::create_dir_all(home.join(".k5")).unwrap();
        std::os::unix::fs::symlink(home.join(".k5"), home.join(".k2")).unwrap();
        let o = offer(&facts(&home, &kc), true);
        assert!(!restore_offered(&o), "{o:?}");
    }
}

/// Steward L3 M1: a marker alone (forged, stray, in K2's own folder or in a
/// ~/.k5 beside it) never takes the way out away: with ~/.k2 a real folder
/// and no K5 vault item, Restore stays on offer.
#[test]
fn t47_a_stray_marker_never_blocks_restore() {
    let kc = MemKeychain::new();
    let home = stranded_home();
    let body = br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/opt/k5/k5-daemon"}}"#;
    std::fs::create_dir_all(home.join(".k5")).unwrap();
    std::fs::write(home.join(".k5").join("takeover.json"), body).unwrap();
    std::fs::write(home.join(".k2").join("takeover.json"), body).unwrap();
    let f = facts(&home, &kc);
    assert_eq!(f.marker, Ok(false));
    assert!(restore_offered(&offer(&f, true)));
}

#[cfg(unix)]
#[test]
fn design_k5_holding_the_lock_is_finishing_and_never_restore() {
    use std::os::unix::io::AsRawFd;
    let home = stranded_home();
    let lock = home.join(".k2").join("daemon.lock");
    let holder = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&lock).unwrap();
    assert_eq!(unsafe { libc::flock(holder.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
    // flock locks belong to the open file: a second open in this process
    // is refused the same way another process would be.
    assert_eq!(lock_held(&lock), Ok(true));
    let o = offer(&facts(&home, &MemKeychain::new()), true);
    assert_eq!(o, Offer::K5Finishing);
    drop(holder);
    assert_eq!(lock_held(&lock), Ok(false));
    assert!(restore_offered(&offer(&facts(&home, &MemKeychain::new()), true)));
    // The test took and dropped the lock: the file is unchanged and free.
    assert_eq!(lock_held(&lock), Ok(false));
}

/// V3 round 3, MUST 1: Restore holds daemon.lock through its last check;
/// while it does, nobody else can take it, and it can't take a lock
/// someone else holds.
#[cfg(unix)]
#[test]
fn restore_holds_the_lock_through_its_last_check() {
    let home = stranded_home();
    let lock = home.join(".k2").join("daemon.lock");
    let held = hold_lock(&lock).expect("free");
    // K5's engine (another open of the lock) can't take it now.
    assert_eq!(lock_held(&lock), Ok(true));
    assert!(hold_lock(&lock).is_err(), "a second taker is refused");
    // Restore's own check reads its own lock as free.
    assert!(restore_offered(&offer(&facts_holding_lock(&home, &MemKeychain::new(), &held), true)));
    drop(held);
    assert_eq!(lock_held(&lock), Ok(false));
}

#[test]
fn t47b_k5_not_installed_offers_download() {
    let home = stranded_home();
    match offer(&facts(&home, &MemKeychain::new()), false) {
        Offer::Interrupted { k5_installed: false, restore: true, .. } => {}
        o => panic!("{o:?}"),
    }
}

#[test]
fn a_fact_that_cant_be_read_blocks_restore() {
    let plain = crate::k5_bridge::handoff::Wording::Plain;
    let f = Facts { marker: Ok(false), lock_held: Ok(false), k2_real_folder: Ok(true), k5_vault_items: Err("keychain locked".into()), wording: plain };
    assert!(!restore_offered(&offer(&f, true)));
    let f = Facts { marker: Err("EACCES".into()), lock_held: Ok(false), k2_real_folder: Ok(true), k5_vault_items: Ok(0), wording: plain };
    assert!(!restore_offered(&offer(&f, true)));
    let f = Facts { marker: Ok(false), lock_held: Err("EIO".into()), k2_real_folder: Ok(true), k5_vault_items: Ok(0), wording: plain };
    assert!(!restore_offered(&offer(&f, true)));
}

#[test]
fn restore_removes_both_flags() {
    let home = stranded_home();
    std::fs::create_dir_all(home.join(".k5")).unwrap();
    std::fs::write(home.join(".k5").join(crate::k5_bridge::pending::PENDING_FILE), b"{}").unwrap();
    remove_pending_flags(&home).unwrap();
    assert!(!crate::k5_bridge::pending::pending_in(&home).is_pending());
    remove_pending_flags(&home).unwrap();
}

// The Steward's v2.4 rows (PRD 12.3.4): the handoff file steers the words
// only; a K5 vault item refuses Restore whatever the file or K2's serve
// record says.

#[cfg(unix)]
const SHA: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

#[cfg(unix)]
fn write_handoff(home: &Path, state: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = crate::k5_bridge::handoff::handoff_path(home).expect("a place on this system");
    let d = p.parent().unwrap();
    std::fs::create_dir_all(d).unwrap();
    std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&p, format!(r#"{{"v":1,"session_sha":"{SHA}","state":"{state}"}}"#)).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[cfg(unix)]
fn write_serve_record(home: &Path) {
    let rec = crate::k5_bridge::records::ServeRecord { v: 1, frozen_session_sha256: Some(SHA.into()), served_at: Some(1), ..Default::default() };
    crate::k5_bridge::records::write_serve_record(&home.join(".k2"), &rec).unwrap();
}

#[cfg(unix)]
fn k5_item() -> MemKeychain {
    let kc = MemKeychain::new();
    kc.put_foreign(K5_VAULT_SERVICE, "kek", b"x");
    kc
}

/// A forged "aborted" with a K5 vault item present: refused.
#[cfg(unix)]
#[test]
fn v24_a_forged_aborted_with_a_k5_item_is_refused() {
    let home = stranded_home();
    write_serve_record(&home);
    write_handoff(&home, "aborted");
    let o = offer(&facts(&home, &k5_item()), true);
    assert!(!restore_offered(&o), "{o:?}");
}

/// K2's serve record deleted, a K5 vault item present: refused.
#[cfg(unix)]
#[test]
fn v24_a_deleted_serve_record_with_a_k5_item_is_refused() {
    let home = stranded_home();
    write_handoff(&home, "serving");
    assert_eq!(crate::k5_bridge::records::read_serve_record(&home.join(".k2")), Ok(None));
    let o = offer(&facts(&home, &k5_item()), true);
    assert!(!restore_offered(&o), "{o:?}");
    // With no handoff file either: row 3 never skips row 2.
    let home = stranded_home();
    let o = offer(&facts(&home, &k5_item()), true);
    assert!(!restore_offered(&o), "{o:?}");
}

/// A stale "serving", no K5 item, no lock holder: Restore, with the
/// mid-switch words and the second confirm.
#[cfg(unix)]
#[test]
fn v24_a_stale_serving_with_no_item_and_no_lock_asks_twice() {
    let home = stranded_home();
    write_serve_record(&home);
    write_handoff(&home, "serving");
    match offer(&facts(&home, &MemKeychain::new()), true) {
        Offer::Interrupted { restore: true, mid_switch: true, .. } => {}
        o => panic!("{o:?}"),
    }
    // "aborted" for the same serve: Restore with the plain words.
    write_handoff(&home, "aborted");
    match offer(&facts(&home, &MemKeychain::new()), true) {
        Offer::Interrupted { restore: true, mid_switch: false, .. } => {}
        o => panic!("{o:?}"),
    }
}

/// Row 1: the lock held refuses whatever the file says.
#[cfg(unix)]
#[test]
fn v24_the_lock_refuses_whatever_the_file_says() {
    let home = stranded_home();
    write_serve_record(&home);
    for state in ["aborted", "committed", "serving"] {
        write_handoff(&home, state);
        let held = hold_lock(&home.join(".k2").join("daemon.lock")).unwrap();
        assert_eq!(offer(&facts(&home, &MemKeychain::new()), true), Offer::K5Finishing, "{state}");
        drop(held);
    }
}
