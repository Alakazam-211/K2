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

// The app's Restore steps (`restore_now`, the Steward's v2.4 review: they
// had no Rust test).

#[cfg(unix)]
fn waiter() -> &'static Waiter {
    Box::leak(Box::new(Waiter::new()))
}

#[cfg(unix)]
const LONG: std::time::Duration = std::time::Duration::from_secs(120);

#[cfg(unix)]
fn flag_up(home: &Path) -> bool {
    crate::k5_bridge::pending::pending_in(home).is_pending()
}

#[cfg(unix)]
#[test]
fn restore_now_removes_the_flag_after_the_person() {
    let home = stranded_home();
    let asked = std::cell::Cell::new(0);
    let yes = || {
        asked.set(asked.get() + 1);
        Ok(())
    };
    assert_eq!(restore_now(&home, &MemKeychain::new(), &yes, false, waiter(), LONG), Ok(Step::Done));
    assert_eq!(asked.get(), 1);
    assert!(!flag_up(&home));
    assert_eq!(lock_held(&home.join(".k2").join("daemon.lock")), Ok(false), "released");
    // Not confirmed: nothing changes.
    let home = stranded_home();
    let no = || Err::<(), String>("Not confirmed".into());
    assert!(restore_now(&home, &MemKeychain::new(), &no, false, waiter(), LONG).is_err());
    assert!(flag_up(&home));
}

/// The lock is taken after the person's step and every fact is checked
/// again under it: K5 taking the lock, or a K5 item appearing, while the
/// person is asked refuses.
#[cfg(unix)]
#[test]
fn restore_now_takes_the_lock_and_checks_again_after_the_person() {
    let home = stranded_home();
    let lock = home.join(".k2").join("daemon.lock");
    let k5_took = std::cell::RefCell::new(None);
    let k5_takes_the_lock = || {
        *k5_took.borrow_mut() = Some(hold_lock(&lock).unwrap());
        Ok::<(), String>(())
    };
    assert!(restore_now(&home, &MemKeychain::new(), &k5_takes_the_lock, false, waiter(), LONG).is_err());
    assert!(flag_up(&home));
    drop(k5_took.take());
    let kc = MemKeychain::new();
    let k5_item_appears = || {
        kc.put_foreign(K5_VAULT_SERVICE, "kek", b"x");
        Ok::<(), String>(())
    };
    assert!(restore_now(&home, &kc, &k5_item_appears, false, waiter(), LONG).is_err());
    assert!(flag_up(&home));
    assert_eq!(lock_held(&lock), Ok(false));
}

/// Mid-switch: the person, then Restore holds the lock and waits; the
/// second confirm finishes it.
#[cfg(unix)]
#[test]
fn restore_now_mid_switch_holds_the_lock_for_the_second_confirm() {
    let home = stranded_home();
    write_serve_record(&home);
    write_handoff(&home, "serving");
    let w = waiter();
    let yes = || Ok::<(), String>(());
    assert_eq!(restore_now(&home, &MemKeychain::new(), &yes, false, w, LONG), Ok(Step::SecondConfirm));
    let lock = home.join(".k2").join("daemon.lock");
    assert_eq!(lock_held(&lock), Ok(true), "the lock is held while it waits");
    assert!(flag_up(&home));
    let never = || Err::<(), String>("the second confirm asks nobody".into());
    assert_eq!(restore_now(&home, &MemKeychain::new(), &never, true, w, LONG), Ok(Step::Done));
    assert!(!flag_up(&home));
    assert_eq!(lock_held(&lock), Ok(false));
}

/// A second confirm with no Restore waiting (never asked, cancelled, or
/// timed out) changes nothing.
#[cfg(unix)]
#[test]
fn a_second_confirm_without_a_waiting_restore_changes_nothing() {
    let home = stranded_home();
    let yes = || Ok::<(), String>(());
    assert!(restore_now(&home, &MemKeychain::new(), &yes, true, waiter(), LONG).is_err());
    assert!(flag_up(&home));
    // Cancelled.
    write_serve_record(&home);
    write_handoff(&home, "serving");
    let w = waiter();
    assert_eq!(restore_now(&home, &MemKeychain::new(), &yes, false, w, LONG), Ok(Step::SecondConfirm));
    w.cancel();
    assert_eq!(lock_held(&home.join(".k2").join("daemon.lock")), Ok(false));
    assert!(restore_now(&home, &MemKeychain::new(), &yes, true, w, LONG).is_err());
    assert!(flag_up(&home));
}

/// The waiting lock drops on its own after the timeout; a late second
/// confirm changes nothing.
#[cfg(unix)]
#[test]
fn the_waiting_lock_drops_after_the_timeout() {
    let home = stranded_home();
    write_serve_record(&home);
    write_handoff(&home, "serving");
    let w = waiter();
    let yes = || Ok::<(), String>(());
    let short = std::time::Duration::from_millis(100);
    assert_eq!(restore_now(&home, &MemKeychain::new(), &yes, false, w, short), Ok(Step::SecondConfirm));
    let lock = home.join(".k2").join("daemon.lock");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while lock_held(&lock) == Ok(true) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(lock_held(&lock), Ok(false), "dropped by the timer, with no call");
    assert!(!w.waiting());
    assert!(restore_now(&home, &MemKeychain::new(), &yes, true, w, short).is_err());
    assert!(flag_up(&home));
}
