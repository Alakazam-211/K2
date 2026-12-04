//! D3 on the real machine layer: what K5's app does before and during a
//! takeover leaves no file of its own open under `~/.k2` (or `~/.k5`) when
//! `release-home` asks, so K5's daemon can rename the home (on Windows an
//! open handle inside the folder stops the rename).
//!
//! The app's start path against a fake home: the import record read (both
//! places), the first-launch facts, the K2 labels' fault log append (the
//! app's only write under the home at start, `event_faults`), the engine's
//! dry run (every preflight read), then the engine's `daemon.lock` taken
//! and `release-home` run. Nothing may stay open.

use std::path::{Path, PathBuf};

use super::os::Os;
use super::real_os::RealOs;

fn fake_user_home() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-d3-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(d.join(".k2/app-state")).unwrap();
    std::fs::write(d.join(".k2/k2.db"), b"db").unwrap();
    std::fs::write(d.join(".k2/app-state/k2-handover.json"), br#"{"v":1,"result":"received"}"#).unwrap();
    d
}

fn plan_for(home: &Path) -> super::plan::Plan {
    let own = super::plan::OwnIds { bundle_id: "dev.k5.app", launch_agents: &["dev.k5.daemon"], cli_names: &["k5"], version: "0.47.0" };
    let mut p = super::plan::Plan::for_this_mac(home, Path::new("/Applications/K5.app"), Path::new("/nonexistent/k5-daemon"), Path::new("/nonexistent/k5"), &own).unwrap();
    // The fake home's own: no launch agents or links of the real account.
    p.old_jobs = vec![super::os::Job { label: "dev.k2.test-none".into(), file: home.join("none.plist") }];
    p.cli_links.clear();
    p.old_app = None;
    p
}

#[test]
fn d3_the_apps_start_path_leaves_nothing_open_under_the_homes() {
    let home = fake_user_home();
    let os = RealOs::new();
    // The app's start path (reads close their files).
    let _ = crate::k5_bridge::import_record::read(&home.join(".k2"));
    let _ = crate::k5_bridge::import_record::read(&crate::paths::k5_home_in(&home));
    let _ = crate::k5_bridge::import_record::first_launch(&home, None);
    // The app's fault log, appended the way `event_faults` does.
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(home.join(".k2/event-faults.log")).unwrap();
        writeln!(f, "a fault").unwrap();
    }
    // The engine's preflight reads (K2's version is unknown here: the dry
    // run's answer doesn't matter, only what it leaves open).
    let t = super::Takeover::new(plan_for(&home), &os, Vec::new());
    let _ = t.dry_run();
    // stop-old's lock, then release-home.
    assert!(os.take_lock(&home.join(".k2"), 1).unwrap());
    let held = os.open_handles_under(&[home.join(".k2")]).unwrap();
    assert_eq!(held.len(), 1, "the engine's own lock is seen: {held:?}");
    let (detail, _) = t.release_home().expect("release-home finds nothing open");
    assert!(detail.contains("no handle"), "{detail}");
    assert!(os.open_handles_under(&[home.join(".k2"), crate::paths::k5_home_in(&home)]).unwrap().is_empty());
    std::fs::remove_dir_all(&home).unwrap();
}

/// The bite: a file the app kept open under the home is found, by path,
/// and release-home refuses (the takeover undoes itself before K5's
/// daemon starts).
#[test]
fn d3_a_file_kept_open_under_the_home_is_found() {
    let home = fake_user_home();
    let os = RealOs::new();
    let kept = std::fs::File::open(home.join(".k2/k2.db")).unwrap();
    let t = super::Takeover::new(plan_for(&home), &os, Vec::new());
    let err = t.release_home().expect_err("an open file under the home");
    assert!(err.0.contains("k2.db"), "{}", err.0);
    drop(kept);
    assert!(t.release_home().is_ok());
    std::fs::remove_dir_all(&home).unwrap();
}

/// The Steward's SHOULD on the real file layer: one run at a time. A
/// second run's lock is refused while the first holds it (a double click);
/// it's free again once the first lets go (or its process dies).
#[test]
fn one_run_at_a_time_on_the_real_layer() {
    let d = std::env::temp_dir().join(format!("k5-runlock-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    let os = RealOs::new();
    let first = os.run_lock(&d).unwrap();
    let Err(e) = os.run_lock(&d) else { panic!("a second run is refused") };
    assert!(e.contains("another takeover run is in progress"), "{e}");
    drop(first);
    drop(os.run_lock(&d).unwrap());
    std::fs::remove_dir_all(&d).unwrap();
}

/// The Steward's NIT: K5's daemon is checked in by the very program the
/// plan started (canonical paths); another K5 daemon, or none, is refused.
#[test]
fn the_daemon_checked_in_is_the_planned_program() {
    use super::real_os::same_program;
    let d = std::env::temp_dir().join(format!("k5-pin-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(d.join("a")).unwrap();
    std::fs::write(d.join("a/k5-daemon"), b"x").unwrap();
    std::fs::write(d.join("other-k5-daemon"), b"x").unwrap();
    std::os::unix::fs::symlink(d.join("a"), d.join("link")).unwrap();
    let want = d.join("a/k5-daemon");
    same_program(Some(&d.join("link/k5-daemon")), &want).unwrap();
    assert_eq!(same_program(Some(&d.join("other-k5-daemon")), &want).unwrap_err().code, "peer-check:path");
    assert_eq!(same_program(None, &want).unwrap_err().code, "peer-check:path");
    std::fs::remove_dir_all(&d).unwrap();
}

/// The Steward's round-2 fix 1 on the real file layer: a folder nobody may
/// search (chmod 000) as `~/.k5` makes every look inside fail with EACCES.
/// The engine's commit check counts that as committed, never "no commit"
/// (the old look read it as missing).
#[test]
fn a_stat_error_counts_as_committed_on_the_real_layer() {
    use std::os::unix::fs::PermissionsExt;
    let home = fake_user_home();
    let os = RealOs::new();
    let t = super::Takeover::new(plan_for(&home), &os, Vec::new());
    assert!(!t.committed(), "nothing there");
    let k5 = home.join(".k5");
    std::fs::create_dir_all(&k5).unwrap();
    assert!(!t.committed(), "an empty ~/.k5");
    let marker = k5.join(crate::takeover_marker::MARKER_FILE);
    std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o000)).unwrap();
    let looked = os.kind_checked(&marker);
    let old_look = os.kind(&marker);
    let committed = t.committed();
    std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    assert!(looked.is_err(), "EACCES under a 000 folder (not root): {looked:?}");
    assert_eq!(old_look, super::os::Kind::Missing, "the old look reads it as missing");
    assert!(committed, "a stat error is a commit");
}
