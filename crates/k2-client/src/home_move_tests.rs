//! The home move on temp homes: every precondition, a crash at each step
//! then a resume or a rollback, fresh installs, and the k2 brand moving
//! nothing. None of these touch the real home.

use super::*;
use std::cell::{Cell, RefCell};

fn tmp_home(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("k5-move-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&p).expect("temp home");
    p
}

fn k5() -> FixedHomeNames {
    FixedHomeNames { moves: true, new: ".k5".into(), old: ".k2".into() }
}

/// A machine whose answers a test sets. The lock is the real file lock
/// (so a held lock is a real held lock); links are made in `style`.
struct TestEnv {
    free: u64,
    same: bool,
    crash_at: Option<MoveStep>,
    style: LinkStyle,
    links_made: RefCell<Vec<LinkStyle>>,
    unlinks: Cell<usize>,
}

impl TestEnv {
    fn ok() -> TestEnv {
        TestEnv { free: u64::MAX, same: true, crash_at: None, style: LinkStyle::Symlink, links_made: RefCell::new(Vec::new()), unlinks: Cell::new(0) }
    }
    fn crash(step: MoveStep) -> TestEnv {
        TestEnv { crash_at: Some(step), ..TestEnv::ok() }
    }
}

impl MoveEnv for TestEnv {
    fn lock_daemon(&self, home: &Path) -> Result<DaemonLock, String> {
        lock_daemon_file(home)
    }
    fn free_bytes(&self, _dir: &Path) -> io::Result<u64> {
        Ok(self.free)
    }
    fn same_volume(&self, _a: &Path, _b: &Path) -> io::Result<bool> {
        Ok(self.same)
    }
    fn link_style(&self) -> LinkStyle {
        self.style
    }
    /// A junction can't be made on Unix: the test machine records that a
    /// junction was asked for and makes a symlink in its place, so the
    /// Windows path runs here too (the Windows lane checks real ones).
    fn link_dir(&self, target: &Path, link: &Path, style: LinkStyle) -> io::Result<()> {
        self.links_made.borrow_mut().push(style);
        make_dir_link(target, link, LinkStyle::Symlink)
    }
    fn unlink_dir(&self, link: &Path) -> io::Result<()> {
        self.unlinks.set(self.unlinks.get() + 1);
        remove_dir_link(link)
    }
    fn checkpoint(&self, step: MoveStep) -> Result<(), MoveError> {
        if self.crash_at == Some(step) {
            Err(MoveError::Crashed(step))
        } else {
            Ok(())
        }
    }
}

/// A K2 home with a database, a token and a nested file.
fn seed_old_home(home: &Path) -> PathBuf {
    let old = home.join(".k2");
    fs::create_dir_all(old.join("logs")).unwrap();
    fs::write(old.join("k2.db"), b"dbdb").unwrap();
    fs::write(old.join("daemon.token"), b"tok").unwrap();
    fs::write(old.join("logs/daemon.log"), b"log").unwrap();
    old
}

fn is_link(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// The finished layout: `.k5` real with the data, `.k2` a link to it.
fn assert_moved(home: &Path) {
    let (old, new) = (home.join(".k2"), home.join(".k5"));
    assert!(is_real_dir(&new), "{} is the real home", new.display());
    assert!(is_link(&old), "{} is a link", old.display());
    assert_eq!(fs::read_link(&old).unwrap(), new, "the link names the new home");
    assert_eq!(fs::read(new.join("k2.db")).unwrap(), b"dbdb");
    assert_eq!(fs::read(new.join("logs/daemon.log")).unwrap(), b"log");
    // An old path still reaches the data, and a write through it lands
    // in the new home.
    assert_eq!(fs::read(old.join("daemon.token")).unwrap(), b"tok");
    fs::write(old.join("probe"), b"p").unwrap();
    assert_eq!(fs::read(new.join("probe")).unwrap(), b"p");
    fs::remove_file(new.join("probe")).unwrap();
}

/// The untouched layout: `.k2` real with the data, no `.k5`.
fn assert_untouched(home: &Path) {
    assert!(is_real_dir(&home.join(".k2")), ".k2 is still the real home");
    assert!(fs::symlink_metadata(home.join(".k5")).is_err(), "no .k5");
    assert_eq!(fs::read(home.join(".k2/k2.db")).unwrap(), b"dbdb");
    assert_eq!(fs::read(home.join(".k2/logs/daemon.log")).unwrap(), b"log");
}

fn outcome(run: Result<MoveRun, MoveError>) -> MoveOutcome {
    run.expect("the move runs").outcome
}

/// With brand k2 nothing moves, whatever the layout.
#[test]
fn with_brand_k2_nothing_moves() {
    let home = tmp_home("k2brand");
    seed_old_home(&home);
    let k2 = FixedHomeNames { moves: false, new: ".k5".into(), old: ".k2".into() };
    assert_eq!(outcome(run_move_at(&home, &k2, &TestEnv::ok(), "K2 test")), MoveOutcome::NotThisBuild);
    assert_untouched(&home);
    assert!(fs::symlink_metadata(journal_path(&home.join(".k2"))).is_err(), "no journal written");
    // A fresh machine under k2 gets nothing either.
    let fresh = tmp_home("k2fresh");
    assert_eq!(outcome(run_move_at(&fresh, &k2, &TestEnv::ok(), "K2 test")), MoveOutcome::NotThisBuild);
    assert!(fs::read_dir(&fresh).unwrap().next().is_none(), "nothing created");
    fs::remove_dir_all(&home).unwrap();
    fs::remove_dir_all(&fresh).unwrap();
}

/// This build's own brand: the default (k2) brand never moves; the k5
/// brand does, from `.k2` to `.k5`.
#[test]
fn the_brand_names_move_only_under_k5() {
    let n = BrandHomeNames;
    assert_eq!(n.moves_home(), crate::brand::BRAND_ID == "k5");
    assert_eq!((n.old_name(), n.new_name()), (".k2", ".k5"));
}

#[test]
fn a_k2_home_moves_and_leaves_a_link() {
    let home = tmp_home("move");
    seed_old_home(&home);
    let run = run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").expect("move");
    let MoveOutcome::Moved(rec) = &run.outcome else { panic!("{:?}", run.outcome) };
    assert_eq!(rec.phase, Phase::Linked);
    assert_eq!((rec.from.clone(), rec.to.clone()), (home.join(".k2"), home.join(".k5")));
    assert!(!rec.fresh);
    assert!(run.lock.is_some(), "the caller holds the move lock through the rewrite");
    // While the move holds it, a daemon can't start: every daemon takes the
    // move lock at boot before daemon.lock. daemon.lock itself is free (a
    // lock inside the folder would stop the rename on Windows).
    assert!(move_lock_taken(&home), "the move lock is held through the move");
    assert!(lock_daemon_file(&home.join(".k5")).is_ok(), "daemon.lock is not held across the move");
    drop(run);
    assert!(!move_lock_taken(&home));
    assert_moved(&home);
    assert_eq!(read_record(&home.join(".k5")).unwrap().unwrap().phase, Phase::Linked);
    assert_eq!(previous_homes(&home.join(".k5")), vec![home.join(".k2")]);
    fs::remove_dir_all(&home).unwrap();
}

/// A second run before the rewrite says "moved" again (the caller's
/// rewrite is still to run); after `done`, "already moved", and the same
/// layout.
#[test]
fn a_second_run_resumes_until_done_then_is_a_no_op() {
    let home = tmp_home("again");
    seed_old_home(&home);
    let env = TestEnv::ok();
    outcome(run_move_at(&home, &k5(), &env, "K5 test"));
    assert!(matches!(outcome(run_move_at(&home, &k5(), &env, "K5 test")), MoveOutcome::Moved(_)));
    set_phase(&home.join(".k5"), Phase::Rewritten).unwrap();
    let wrote = RefCell::new(None);
    struct M<'a>(&'a RefCell<Option<PathBuf>>);
    impl HomeMarker for M<'_> {
        fn write_moved(&self, real: &Path, rec: &MoveRecord) -> io::Result<()> {
            assert_eq!(rec.phase, Phase::Rewritten, "the marker comes after the rewrite");
            *self.0.borrow_mut() = Some(real.to_path_buf());
            Ok(())
        }
        fn remove(&self, _real: &Path) -> io::Result<()> {
            unreachable!("no rollback here")
        }
    }
    assert!(finish(&home.join(".k5"), &M(&wrote)).unwrap(), "a rewritten move is marked");
    let real = dunce::canonicalize(home.join(".k5")).unwrap();
    assert_eq!(wrote.borrow().clone(), Some(real), "the marker lives in the resolved real folder");
    assert_eq!(read_record(&home.join(".k5")).unwrap().unwrap().phase, Phase::Done);
    assert_eq!(outcome(run_move_at(&home, &k5(), &env, "K5 test")), MoveOutcome::AlreadyMoved { home: home.join(".k5") });
    assert_moved(&home);
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_running_daemon_refuses_the_move() {
    let home = tmp_home("daemon");
    let old = seed_old_home(&home);
    let held = lock_daemon_file(&old).expect("a daemon holds the home");
    match outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")) {
        MoveOutcome::Refused(Refusal::DaemonRunning { .. }) => {}
        other => panic!("{other:?}"),
    }
    assert_untouched(&home);
    drop(held);
    assert!(matches!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::Moved(_)));
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn too_little_space_refuses_the_move() {
    let home = tmp_home("space");
    seed_old_home(&home);
    let env = TestEnv { free: MIN_FREE_BYTES, ..TestEnv::ok() };
    match outcome(run_move_at(&home, &k5(), &env, "K5 test")) {
        MoveOutcome::Refused(Refusal::NotEnoughSpace { need, free }) => {
            assert_eq!(free, MIN_FREE_BYTES);
            assert_eq!(need, MIN_FREE_BYTES + 4, "room for the rewrite plus the database's size");
        }
        other => panic!("{other:?}"),
    }
    assert_untouched(&home);
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn another_volume_refuses_the_move() {
    let home = tmp_home("volume");
    seed_old_home(&home);
    let env = TestEnv { same: false, ..TestEnv::ok() };
    assert!(matches!(outcome(run_move_at(&home, &k5(), &env, "K5 test")), MoveOutcome::Refused(Refusal::OtherVolume { .. })));
    assert_untouched(&home);
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn an_existing_k5_home_refuses_the_move() {
    let home = tmp_home("both");
    seed_old_home(&home);
    fs::create_dir_all(home.join(".k5")).unwrap();
    fs::write(home.join(".k5/other"), b"o").unwrap();
    assert!(matches!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::Refused(Refusal::BothReal { .. })));
    assert!(is_real_dir(&home.join(".k2")) && is_real_dir(&home.join(".k5")));
    assert_eq!(fs::read(home.join(".k5/other")).unwrap(), b"o");
    assert_eq!(fs::read(home.join(".k2/k2.db")).unwrap(), b"dbdb");
    fs::remove_dir_all(&home).unwrap();

    // A file squatting `.k5` is refused too.
    let home = tmp_home("squat");
    seed_old_home(&home);
    fs::write(home.join(".k5"), b"x").unwrap();
    assert!(matches!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::Refused(Refusal::NewHomeTaken { .. })));
    assert!(is_real_dir(&home.join(".k2")));
    assert_eq!(fs::read(home.join(".k5")).unwrap(), b"x");
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn an_old_name_that_is_a_file_refuses_the_move() {
    let home = tmp_home("file");
    fs::write(home.join(".k2"), b"x").unwrap();
    assert!(matches!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::Refused(Refusal::OldNotAFolder { .. })));
    assert!(fs::symlink_metadata(home.join(".k5")).is_err());
    fs::remove_dir_all(&home).unwrap();
}

/// 7.3: a `.k2` that links elsewhere is never followed: `.k5` links to the
/// same place and nothing moves.
#[test]
fn a_k2_linked_elsewhere_is_not_moved() {
    let home = tmp_home("elsewhere");
    let data = home.join("data-disk/k2-home");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("k2.db"), b"dbdb").unwrap();
    make_dir_link(&data, &home.join(".k2"), LinkStyle::Symlink).unwrap();
    assert_eq!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::LinkedElsewhere { target: data.clone() });
    assert_eq!(fs::read_link(home.join(".k5")).unwrap(), data);
    assert_eq!(fs::read_link(home.join(".k2")).unwrap(), data, "the old link is left alone");
    assert!(is_real_dir(&data));
    // Again: the same answer, nothing changes.
    assert_eq!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::LinkedElsewhere { target: data.clone() });
    fs::remove_dir_all(&home).unwrap();
}

/// Fresh installs get what upgrades get: a new home and the old name's link.
#[test]
fn a_fresh_install_gets_the_new_home_and_the_link() {
    let home = tmp_home("fresh");
    let env = TestEnv::ok();
    let MoveOutcome::FreshInit(rec) = outcome(run_move_at(&home, &k5(), &env, "K5 test")) else { panic!("fresh") };
    assert!(rec.fresh);
    assert!(is_real_dir(&home.join(".k5")));
    assert_eq!(fs::read_link(home.join(".k2")).unwrap(), home.join(".k5"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(home.join(".k5")).unwrap().permissions().mode() & 0o777, 0o700, "owner-only");
    }
    assert!(previous_homes(&home.join(".k5")).is_empty(), "nothing lived anywhere else");
    fs::remove_dir_all(&home).unwrap();
}

/// A `.k5` with no `.k2` and no journal (a person removed the link): the
/// link comes back.
#[test]
fn a_missing_link_is_healed() {
    let home = tmp_home("heal");
    fs::create_dir_all(home.join(".k5")).unwrap();
    assert_eq!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::AlreadyMoved { home: home.join(".k5") });
    assert_eq!(fs::read_link(home.join(".k2")).unwrap(), home.join(".k5"));
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_dangling_link_to_the_new_home_is_refused() {
    let home = tmp_home("dangle");
    make_dir_link(&home.join(".k5"), &home.join(".k2"), LinkStyle::Symlink).unwrap();
    assert!(matches!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::Refused(Refusal::DanglingLink { .. })));
    assert!(fs::symlink_metadata(home.join(".k5")).is_err(), "no empty home made in its place");
    fs::remove_dir_all(&home).unwrap();
}

/// A crash at each step; the next run finishes the move, with the data
/// intact and the journal at `linked`.
#[test]
fn a_crash_at_each_step_resumes_on_the_next_run() {
    for step in MoveStep::ALL {
        let home = tmp_home("crash-resume");
        seed_old_home(&home);
        match run_move_at(&home, &k5(), &TestEnv::crash(step), "K5 test") {
            Err(MoveError::Crashed(s)) => assert_eq!(s, step),
            other => panic!("{step:?}: {other:?}"),
        }
        let run = run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").expect("resume");
        let MoveOutcome::Moved(rec) = &run.outcome else { panic!("{step:?}: {:?}", run.outcome) };
        assert_eq!(rec.phase, Phase::Linked, "{step:?}");
        assert!(run.lock.is_some(), "{step:?}: the resume holds the lock for the rewrite");
        drop(run);
        assert_moved(&home);
        fs::remove_dir_all(&home).unwrap();
    }
}

/// A crash at each step, then a rollback: the home is back at its old
/// name with its data, no link, no `.k5`, and the journal kept aside.
#[test]
fn a_crash_at_each_step_rolls_back() {
    for step in MoveStep::ALL {
        let home = tmp_home("crash-back");
        seed_old_home(&home);
        assert!(matches!(run_move_at(&home, &k5(), &TestEnv::crash(step), "K5 test"), Err(MoveError::Crashed(_))), "{step:?}");
        let env = TestEnv::ok();
        let back = rollback_move_at(&home, &k5(), &env, &NoMarker).unwrap_or_else(|e| panic!("{step:?}: {e}"));
        assert_eq!(back.home, home.join(".k2"), "{step:?}");
        assert_untouched(&home);
        assert!(back.journal.starts_with(move_dir(&home.join(".k2"))), "{step:?}");
        let kept: MoveRecord = serde_json::from_slice(&fs::read(&back.journal).unwrap()).unwrap();
        assert_eq!(kept.phase, Phase::RolledBack);
        assert!(read_record(&home.join(".k2")).unwrap().is_none(), "{step:?}: no live journal left");
        // And the move can run again from scratch.
        assert!(matches!(outcome(run_move_at(&home, &k5(), &env, "K5 test")), MoveOutcome::Moved(_)), "{step:?}");
        assert_moved(&home);
        fs::remove_dir_all(&home).unwrap();
    }
}

#[test]
fn a_finished_move_rolls_back_and_a_daemon_blocks_it() {
    let home = tmp_home("back");
    seed_old_home(&home);
    let env = TestEnv::ok();
    drop(run_move_at(&home, &k5(), &env, "K5 test").unwrap());
    let held = lock_daemon_file(&home.join(".k5")).unwrap();
    match rollback_move_at(&home, &k5(), &env, &NoMarker) {
        Err(MoveError::Refused(Refusal::DaemonRunning { .. })) => {}
        other => panic!("{other:?}"),
    }
    assert_moved(&home);
    drop(held);
    rollback_move_at(&home, &k5(), &env, &NoMarker).expect("rollback");
    assert_eq!(env.unlinks.get(), 1, "the link was removed with unlink, never a recursive delete");
    assert_untouched(&home);
    assert!(matches!(rollback_move_at(&home, &k5(), &env, &NoMarker), Err(MoveError::NothingToUndo)));
    fs::remove_dir_all(&home).unwrap();
}

/// The Windows path: the old name becomes a directory junction (asked of
/// the machine as a junction; the test machine stands one in).
#[test]
fn the_windows_path_asks_for_a_junction() {
    let home = tmp_home("junction");
    seed_old_home(&home);
    let env = TestEnv { style: LinkStyle::Junction, ..TestEnv::ok() };
    drop(run_move_at(&home, &k5(), &env, "K5 test").unwrap());
    assert_eq!(*env.links_made.borrow(), vec![LinkStyle::Junction]);
    assert_moved(&home);
    let fresh = tmp_home("junction-fresh");
    let env = TestEnv { style: LinkStyle::Junction, ..TestEnv::ok() };
    outcome(run_move_at(&fresh, &k5(), &env, "K5 test"));
    assert_eq!(*env.links_made.borrow(), vec![LinkStyle::Junction], "fresh installs get a junction too");
    assert_eq!(LinkStyle::native(), if cfg!(windows) { LinkStyle::Junction } else { LinkStyle::Symlink });
    fs::remove_dir_all(&home).unwrap();
    fs::remove_dir_all(&fresh).unwrap();
}

#[test]
fn removing_a_link_refuses_a_real_folder() {
    let home = tmp_home("unlink");
    fs::create_dir_all(home.join("real")).unwrap();
    assert!(remove_dir_link(&home.join("real")).is_err());
    assert!(is_real_dir(&home.join("real")));
    fs::remove_dir_all(&home).unwrap();
}

/// The real machine answers for a temp folder: room, one volume.
#[test]
fn the_system_env_measures_the_temp_folder() {
    let home = tmp_home("sys");
    fs::create_dir_all(home.join("a")).unwrap();
    assert!(SystemEnv.free_bytes(&home).unwrap() > 0);
    assert!(SystemEnv.same_volume(&home.join("a"), &home).unwrap());
    fs::remove_dir_all(&home).unwrap();
}

/// A marker that is a file in the real home, as L3's `takeover.json` is,
/// and records each call.
struct FileMarker {
    calls: RefCell<Vec<String>>,
    fail_remove: bool,
}

impl FileMarker {
    fn new() -> FileMarker {
        FileMarker { calls: RefCell::new(Vec::new()), fail_remove: false }
    }
}

impl HomeMarker for FileMarker {
    fn write_moved(&self, real: &Path, _rec: &MoveRecord) -> io::Result<()> {
        self.calls.borrow_mut().push("write".into());
        fs::write(real.join("takeover.json"), b"{}")
    }
    fn remove(&self, real: &Path) -> io::Result<()> {
        self.calls.borrow_mut().push(format!("remove:{}", real.file_name().unwrap().to_string_lossy()));
        if self.fail_remove {
            return Err(io::Error::other("refused"));
        }
        match fs::remove_file(real.join("takeover.json")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

/// The marker is written last: only once the move is rewritten, and not
/// while an update is pending; then the journal says done.
#[test]
fn the_marker_waits_for_the_rewrite_and_no_pending_update() {
    let home = tmp_home("marker");
    seed_old_home(&home);
    drop(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").unwrap());
    let new = home.join(".k5");
    let m = FileMarker::new();
    assert!(!finish_after_ready_at(&new, &m).unwrap(), "not before the rewrite");
    set_phase(&new, Phase::Rewritten).unwrap();
    fs::create_dir_all(new.join("update")).unwrap();
    fs::write(new.join("update/pending.json"), b"{}").unwrap();
    assert!(!finish_after_ready_at(&new, &m).unwrap(), "not while an update is pending");
    assert!(m.calls.borrow().is_empty());
    fs::remove_file(new.join("update/pending.json")).unwrap();
    assert!(finish_after_ready_at(&new, &m).unwrap());
    assert!(new.join("takeover.json").is_file());
    assert_eq!(read_record(&new).unwrap().unwrap().phase, Phase::Done);
    assert!(!finish_after_ready_at(&new, &m).unwrap(), "once");
    assert_eq!(*m.calls.borrow(), vec!["write".to_string()]);
    // A build that moves no home never marks one.
    let k2 = FixedHomeNames { moves: false, new: ".k5".into(), old: ".k2".into() };
    assert!(!finish_after_ready(&k2, &m).unwrap());
    fs::remove_dir_all(&home).unwrap();
}

/// A rollback removes the marker first, so the K2 the home goes back to
/// doesn't stop with exit 77; when it can't, nothing is undone.
#[test]
fn a_rollback_removes_the_marker_first_or_undoes_nothing() {
    let home = tmp_home("marker-back");
    seed_old_home(&home);
    drop(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").unwrap());
    let new = home.join(".k5");
    set_phase(&new, Phase::Rewritten).unwrap();
    let m = FileMarker::new();
    finish(&new, &m).unwrap();
    assert!(new.join("takeover.json").is_file());

    let stuck = FileMarker { fail_remove: true, ..FileMarker::new() };
    match rollback_move_at(&home, &k5(), &TestEnv::ok(), &stuck) {
        Err(MoveError::Io { what, .. }) => assert!(what.contains("marker"), "{what}"),
        other => panic!("{other:?}"),
    }
    assert_moved(&home);
    assert!(new.join("takeover.json").is_file(), "nothing undone");

    rollback_move_at(&home, &k5(), &TestEnv::ok(), &m).expect("rollback");
    assert_eq!(*m.calls.borrow(), vec!["write".to_string(), "remove:.k5".to_string()], "removed while the home was still .k5");
    assert_untouched(&home);
    assert!(!home.join(".k2/takeover.json").exists(), "the home handed back has no marker");
    fs::remove_dir_all(&home).unwrap();
}

// The move lock (the Steward's shape A, 12-02): a lock BESIDE the home
// folders, held across every rename; daemon.lock only proved free, never
// held across one; a rename that keeps failing leaves the home as it was.

/// A second holder of the move lock: its own open of the file, so the
/// lock conflicts even inside this process (flock is per open file).
fn hold_move_lock_elsewhere(user_home: &Path) -> fs::File {
    let f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(move_lock_path(user_home)).unwrap();
    f.try_lock().expect("the move lock is free");
    f
}

/// Whether some holder has the move lock (asked through another open).
fn move_lock_taken(user_home: &Path) -> bool {
    let f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(move_lock_path(user_home)).unwrap();
    match f.try_lock() {
        Ok(()) => {
            f.unlock().unwrap();
            false
        }
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(e)) => panic!("{e}"),
    }
}

/// A machine that records, at every rename of a home folder, whether the
/// move lock is held and whether `daemon.lock` in that folder is free; its
/// renames can be made to fail every time with `fail` (ResourceBusy is the
/// kind Unix tries again; an open file does it on Windows), and a hook can
/// write into the folder first.
struct RenameEnv {
    user: PathBuf,
    fail: Option<io::ErrorKind>,
    /// Bytes written into `<from>/daemon.lock` before each rename.
    write_daemon_lock: Option<&'static [u8]>,
    /// (from, move lock held, daemon.lock free)
    renames: RefCell<Vec<(PathBuf, bool, bool)>>,
}

impl RenameEnv {
    fn new(user: &Path, fail: bool) -> RenameEnv {
        RenameEnv { user: user.to_path_buf(), fail: fail.then_some(io::ErrorKind::ResourceBusy), write_daemon_lock: None, renames: RefCell::new(Vec::new()) }
    }
}

impl MoveEnv for RenameEnv {
    fn lock_daemon(&self, home: &Path) -> Result<DaemonLock, String> {
        lock_daemon_file(home)
    }
    fn free_bytes(&self, _dir: &Path) -> io::Result<u64> {
        Ok(u64::MAX)
    }
    fn same_volume(&self, _a: &Path, _b: &Path) -> io::Result<bool> {
        Ok(true)
    }
    fn rename_dir(&self, from: &Path, to: &Path) -> io::Result<()> {
        let free = lock_daemon_file(from).is_ok();
        if let Some(bytes) = self.write_daemon_lock {
            fs::write(from.join("daemon.lock"), bytes).unwrap();
        }
        self.renames.borrow_mut().push((from.to_path_buf(), move_lock_taken(&self.user), free));
        if let Some(kind) = self.fail {
            return Err(io::Error::from(kind));
        }
        fs::rename(from, to)
    }
}

/// The marker as a file in the home (L3's is `takeover.json` there; a build
/// with the bridge only).
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
struct TakeoverFile;
#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
impl HomeMarker for TakeoverFile {
    fn write_moved(&self, real_home: &Path, _record: &MoveRecord) -> io::Result<()> {
        fs::write(real_home.join(crate::takeover_marker::MARKER_FILE), b"{}")
    }
    fn remove(&self, real_home: &Path) -> io::Result<()> {
        match fs::remove_file(real_home.join(crate::takeover_marker::MARKER_FILE)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

#[test]
fn the_move_and_its_undo_hold_the_move_lock_and_never_daemon_lock_across_a_rename() {
    let home = tmp_home("order");
    seed_old_home(&home);
    let env = RenameEnv::new(&home, false);
    let run = run_move_at(&home, &k5(), &env, "K5 test").unwrap();
    assert!(matches!(run.outcome, MoveOutcome::Moved(_)), "{:?}", run.outcome);
    assert!(run.lock.is_some(), "the caller holds the move lock through the rewrite");
    assert!(move_lock_taken(&home), "held until the caller drops it");
    drop(run);
    assert!(!move_lock_taken(&home), "let go after");
    assert_eq!(*env.renames.borrow(), vec![(home.join(".k2"), true, true)], "at the rename: move lock held, daemon.lock free");
    assert_moved(&home);
    let undo = RenameEnv::new(&home, false);
    rollback_move_at(&home, &k5(), &undo, &NoMarker).expect("rollback");
    assert_eq!(*undo.renames.borrow(), vec![(home.join(".k5"), true, true)], "the undo's rename: move lock held, daemon.lock free");
    assert!(!move_lock_taken(&home));
    assert_untouched(&home);
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_held_move_lock_refuses_the_move_and_its_undo() {
    let home = tmp_home("movelock");
    seed_old_home(&home);
    let other = hold_move_lock_elsewhere(&home);
    match outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")) {
        MoveOutcome::Refused(Refusal::MoveLocked { .. }) => {}
        other => panic!("{other:?}"),
    }
    assert_untouched(&home);
    drop(other);
    drop(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").unwrap());
    let other = hold_move_lock_elsewhere(&home);
    match rollback_move_at(&home, &k5(), &TestEnv::ok(), &NoMarker) {
        Err(MoveError::Refused(Refusal::MoveLocked { .. })) => {}
        other => panic!("{other:?}"),
    }
    assert_moved(&home);
    drop(other);
    fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_rename_that_keeps_failing_leaves_the_home_as_it_was_with_no_journal() {
    let home = tmp_home("stuck");
    let old = seed_old_home(&home);
    let env = RenameEnv::new(&home, true);
    let err = run_move_at(&home, &k5(), &env, "K5 test").expect_err("the rename fails");
    let text = err.to_string();
    assert!(text.contains("nothing was moved") && text.contains("the journal was removed"), "{text}");
    assert_eq!(env.renames.borrow().len(), RENAME_TRIES, "tried again before giving up");
    assert_untouched(&home);
    assert_eq!(read_record(&old).unwrap(), None, "no 'planned' journal for the next boot to find");
    assert!(!old.join("run").exists(), "the journal's folders the move made are gone");
    assert!(!old.join("daemon.lock").exists(), "the proof's empty lock file is gone");
    // No fresh ~/.k5 beside it, so the next start moves it (never BothReal).
    assert!(matches!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::Moved(_)));
    assert_moved(&home);
    fs::remove_dir_all(&home).unwrap();
}

#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
#[test]
fn an_undo_whose_rename_keeps_failing_puts_the_link_and_the_marker_back() {
    let home = tmp_home("undo-stuck");
    seed_old_home(&home);
    drop(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").unwrap());
    let marker = home.join(".k5").join(crate::takeover_marker::MARKER_FILE);
    fs::write(&marker, b"{\"m\":1}").unwrap();
    let env = RenameEnv::new(&home, true);
    let text = rollback_move_at(&home, &k5(), &env, &TakeoverFile).expect_err("the rename fails").to_string();
    assert!(text.contains("links to") && text.contains("the marker is back"), "{text}");
    assert_eq!(env.renames.borrow().len(), RENAME_TRIES);
    assert_moved(&home);
    assert_eq!(fs::read(&marker).unwrap(), b"{\"m\":1}", "the marker's bytes are back");
    assert!(read_record(&home.join(".k5")).unwrap().is_some(), "the move's journal stays: the move is whole");
    rollback_move_at(&home, &k5(), &TestEnv::ok(), &TakeoverFile).expect("with the rename working, the undo finishes");
    assert_untouched(&home);
    fs::remove_dir_all(&home).unwrap();
}

/// The Steward's NIT: on Unix an open file never stops a rename, so a
/// permission error is not tried again (only "busy" is).
#[test]
fn a_permission_error_is_not_tried_again_on_unix() {
    let home = tmp_home("perm");
    seed_old_home(&home);
    let env = RenameEnv { fail: Some(io::ErrorKind::PermissionDenied), ..RenameEnv::new(&home, false) };
    run_move_at(&home, &k5(), &env, "K5 test").expect_err("the rename fails");
    assert_eq!(env.renames.borrow().len(), 1, "one try");
    assert_untouched(&home);
    fs::remove_dir_all(&home).unwrap();
}

/// The cleanup after a failed move removes a `daemon.lock` only when the
/// move's own proof made it and it is still empty: anything written into it
/// meanwhile stays.
#[test]
fn a_failed_move_removes_only_an_empty_daemon_lock_it_made() {
    let home = tmp_home("lockfile");
    let old = seed_old_home(&home);
    let env = RenameEnv { write_daemon_lock: Some(b"4242"), ..RenameEnv::new(&home, true) };
    run_move_at(&home, &k5(), &env, "K5 test").expect_err("the rename fails");
    assert_eq!(fs::read(old.join("daemon.lock")).unwrap(), b"4242", "a daemon.lock with something in it stays");
    // One that was there before the move stays too, empty or not.
    let home2 = tmp_home("lockfile2");
    let old2 = seed_old_home(&home2);
    fs::write(old2.join("daemon.lock"), b"").unwrap();
    run_move_at(&home2, &k5(), &RenameEnv::new(&home2, true), "K5 test").expect_err("the rename fails");
    assert!(old2.join("daemon.lock").exists(), "a daemon.lock that was there before stays");
    fs::remove_dir_all(&home).unwrap();
    fs::remove_dir_all(&home2).unwrap();
}

/// The Steward's S1: a move lock this process already holds (K5's daemon
/// from its boot) is shared by its own move, however the home is spelled.
#[test]
fn a_move_lock_held_in_this_process_is_shared_by_its_own_move() {
    let home = tmp_home("shared");
    seed_old_home(&home);
    let spelled = PathBuf::from(format!("{}/", home.display()));
    let boot = lock_move(&spelled, Duration::ZERO).expect("the boot's take");
    let t = std::time::Instant::now();
    let run = run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").expect("runs");
    assert!(matches!(run.outcome, MoveOutcome::Moved(_)), "{:?}", run.outcome);
    assert!(t.elapsed() < MOVER_WAIT, "no wait on its own lock");
    drop(run);
    assert!(move_lock_taken(&home), "still the boot's");
    drop(boot);
    assert!(!move_lock_taken(&home));
    fs::remove_dir_all(&home).unwrap();
}

/// The lock file is the user's alone and never followed through a link
/// (`O_NOFOLLOW`): a link at its name can't be used, so no move runs.
#[test]
fn the_lock_file_is_owner_only_and_never_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let home = tmp_home("lockmode");
    drop(lock_move(&home, Duration::ZERO).expect("taken"));
    assert_eq!(fs::metadata(move_lock_path(&home)).unwrap().permissions().mode() & 0o777, 0o600);
    let home2 = tmp_home("locklink");
    seed_old_home(&home2);
    let target = home2.join("elsewhere");
    fs::write(&target, b"").unwrap();
    std::os::unix::fs::symlink(&target, move_lock_path(&home2)).unwrap();
    assert!(matches!(lock_move(&home2, Duration::ZERO), Err(MoveLockError::Unusable(_))));
    match outcome(run_move_at(&home2, &k5(), &TestEnv::ok(), "K5 test")) {
        MoveOutcome::Refused(Refusal::MoveLockUnusable { .. }) => {}
        other => panic!("{other:?}"),
    }
    assert_untouched(&home2);
    fs::remove_dir_all(&home).unwrap();
    fs::remove_dir_all(&home2).unwrap();
}

/// D4: a `~/.k5` that holds nothing of a home (a start that made one after
/// a failed move) is set aside, never deleted, and the move goes on.
#[test]
fn d4_an_unused_k5_folder_is_set_aside_and_the_move_goes_on() {
    let home = tmp_home("leftover");
    seed_old_home(&home);
    fs::create_dir_all(home.join(".k5/run")).unwrap();
    fs::write(home.join(".k5/daemon.lock"), b"").unwrap();
    assert!(is_unused_leftover(&home.join(".k5")));
    let run = run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").expect("the move runs");
    assert!(matches!(run.outcome, MoveOutcome::Moved(_)), "{:?}", run.outcome);
    drop(run);
    assert_moved(&home);
    let aside: Vec<String> = fs::read_dir(&home)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".k5.unused-"))
        .collect();
    assert_eq!(aside.len(), 1, "set aside once: {aside:?}");
    assert!(is_real_dir(&home.join(&aside[0]).join("run")), "kept, not deleted");
    fs::remove_dir_all(&home).unwrap();
}

/// The scientist's 0.47.1 ask: what an undecided K5 0.47.0 makes at launch
/// in its home (the voice plugin's `create_dir_all` of `voice-device`, an
/// empty folder; 0.47.1 puts it in a folder of the process's own under the
/// temp folder while the first screen waits) never stops the move.
#[test]
fn d4_the_voice_plugins_empty_folder_never_stops_the_move() {
    let home = tmp_home("voicedev");
    seed_old_home(&home);
    fs::create_dir_all(home.join(".k5/voice-device")).unwrap();
    assert!(is_unused_leftover(&home.join(".k5")));
    let run = run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test").expect("the move runs");
    assert!(matches!(run.outcome, MoveOutcome::Moved(_)), "{:?}", run.outcome);
    drop(run);
    assert_moved(&home);
    fs::remove_dir_all(&home).unwrap();
}

/// D4's bite: a byte of content (a database, a vault, a link) and it is a
/// home: not a leftover, so both real stays a refusal.
#[test]
fn d4_a_k5_folder_with_anything_in_it_is_not_a_leftover() {
    let home = tmp_home("notleftover");
    let db = home.join("db");
    fs::create_dir_all(&db).unwrap();
    fs::write(db.join("k2.db"), b"x").unwrap();
    assert!(!is_unused_leftover(&db), "a database");
    let vault = home.join("vault");
    fs::create_dir_all(vault.join("vault")).unwrap();
    fs::write(vault.join("vault/vault.db"), b"v").unwrap();
    assert!(!is_unused_leftover(&vault), "a nested vault");
    let with_link = home.join("withlink");
    fs::create_dir_all(&with_link).unwrap();
    std::os::unix::fs::symlink("/etc", with_link.join("l")).unwrap();
    assert!(!is_unused_leftover(&with_link), "a link inside");
    let link = home.join("linked");
    std::os::unix::fs::symlink(&db, &link).unwrap();
    assert!(!is_unused_leftover(&link), "a link to a folder");
    assert!(!is_unused_leftover(&home.join("missing")));
    // And the move refuses on such a `.k5`.
    seed_old_home(&home);
    fs::create_dir_all(home.join(".k5")).unwrap();
    fs::write(home.join(".k5/k2.db"), b"x").unwrap();
    assert!(matches!(outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test")), MoveOutcome::Refused(Refusal::BothReal { .. })));
    fs::remove_dir_all(&home).unwrap();
}

/// D4: a `planned` journal a stopped move left in `~/.k2` is kept as rolled
/// back by the next run, whether it moves or refuses (here a daemon runs,
/// so it refuses); K2's home is otherwise as it was.
#[test]
fn d4_a_stale_planned_journal_in_k2_is_cleared() {
    let home = tmp_home("planned");
    let old = seed_old_home(&home);
    let rec = MoveRecord {
        schema: SCHEMA,
        phase: Phase::Planned,
        from: old.clone(),
        to: home.join(".k5"),
        by: "K5 test".into(),
        started_ms: 1,
        updated_ms: 1,
        fresh: false,
    };
    write_record(&old, &rec).unwrap();
    let held = lock_daemon_file(&old).expect("a daemon holds the home");
    let out = outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test"));
    assert!(matches!(out, MoveOutcome::Refused(Refusal::DaemonRunning { .. })), "{out:?}");
    drop(held);
    assert!(read_record(&old).unwrap().is_none(), "no planned journal left in ~/.k2");
    assert!(fs::read_dir(move_dir(&old)).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("rolled-back-")));
    assert_untouched(&home);
    fs::remove_dir_all(&home).unwrap();
}

/// D6: `daemon.lock` is made 0600, and a 0644 one from an older build is
/// tightened; a link at its name is never followed.
#[test]
fn d6_daemon_lock_is_the_users_alone() {
    use std::os::unix::fs::PermissionsExt;
    let home = tmp_home("lockmode");
    let p = home.join("daemon.lock");
    drop(open_daemon_lock(&p).unwrap());
    assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
    fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
    drop(lock_daemon_file(&home).unwrap());
    assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600, "tightened");
    fs::remove_file(&p).unwrap();
    fs::write(home.join("target"), b"").unwrap();
    std::os::unix::fs::symlink(home.join("target"), &p).unwrap();
    assert!(open_daemon_lock(&p).is_err(), "never through a link");
    fs::remove_dir_all(&home).unwrap();
}

/// 11.3a (12-02): K5's move never accepts a handed-over `daemon.lock`. A
/// lock held by another open file description (a handed-in fd, in this
/// very process) makes the move refuse: it takes `daemon.lock` itself.
#[test]
fn the_move_takes_daemon_lock_itself_and_refuses_a_held_one() {
    let home = tmp_home("handedin");
    let old = seed_old_home(&home);
    let handed_in = lock_daemon_file(&old).expect("the fd a hand-off would carry");
    let out = outcome(run_move_at(&home, &k5(), &TestEnv::ok(), "K5 test"));
    assert!(matches!(out, MoveOutcome::Refused(Refusal::DaemonRunning { .. })), "{out:?}");
    drop(handed_in);
    assert!(is_real_dir(&home.join(".k2")) && fs::symlink_metadata(home.join(".k5")).is_err());
    fs::remove_dir_all(&home).unwrap();
}

/// 0.47.3 (12-09): an undo's proof that no daemon runs releases
/// `daemon.lock` and leaves no lock file it made; one that was there stays
/// (free); a held one still refuses.
#[test]
fn an_undos_proof_leaves_no_lock_file_it_made_and_nothing_held() {
    let home = tmp_home("prove");
    let k5 = home.join(".k5");
    fs::create_dir_all(&k5).unwrap();
    prove_no_daemon(&TestEnv::ok(), &k5).unwrap();
    assert!(fs::symlink_metadata(k5.join("daemon.lock")).is_err(), "no lock file left by the proof");
    drop(open_daemon_lock(&k5.join("daemon.lock")).unwrap());
    prove_no_daemon(&TestEnv::ok(), &k5).unwrap();
    assert!(k5.join("daemon.lock").is_file(), "a lock file that was there stays");
    drop(lock_daemon_file(&k5).expect("nothing holds it after the proof"));
    let held = lock_daemon_file(&k5).unwrap();
    assert!(prove_no_daemon(&TestEnv::ok(), &k5).is_err(), "a held lock refuses");
    drop(held);
    fs::remove_dir_all(&home).unwrap();
}
