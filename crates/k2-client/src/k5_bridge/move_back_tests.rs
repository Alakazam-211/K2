//! Move back (PRD 12.3.5, v2.4): the conditions, the steps, the crash rows
//! and the stored-path rule (Q19).

use std::cell::Cell;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use super::*;
use crate::k5_bridge::keychain::MemKeychain;

struct Code(bool);
impl CodeCheck for Code {
    fn satisfies(&self, _p: &Path, _r: &str) -> Result<bool, String> {
        Ok(self.0)
    }
}

struct Stored {
    journal: Journal,
    rows: Cell<usize>,
    /// Rows left once the journal is rolled back.
    after_rollback: usize,
    rolled: Cell<bool>,
}
impl Stored {
    fn clean() -> Stored {
        Stored { journal: Journal::NoJournal, rows: Cell::new(0), after_rollback: 0, rolled: Cell::new(false) }
    }
}
impl StoredPaths for Stored {
    fn rollback(&self, _k5: &Path) -> Journal {
        self.rolled.set(true);
        if self.journal == Journal::RolledBack {
            self.rows.set(self.after_rollback);
        }
        self.journal.clone()
    }
    fn rows_under_k5(&self, _k5: &Path) -> Result<usize, String> {
        Ok(self.rows.get())
    }
}

struct StopAfter(Step);
impl Crash for StopAfter {
    fn after(&self, step: Step) -> Result<(), String> {
        if step == self.0 {
            Err(format!("stopped after {step:?}"))
        } else {
            Ok(())
        }
    }
}

const NOW: u64 = 1_800_000_000;

fn uid() -> u32 {
    crate::k5_bridge::moved::own_uid()
}

/// A home as K5's move leaves it: a private ~/.k5 with K2's files, and
/// ~/.k2 a link to it.
fn moved_home() -> PathBuf {
    let home = std::env::temp_dir().join(format!("k5-moveback-{}", uuid::Uuid::new_v4()));
    let k5 = home.join(".k5");
    std::fs::create_dir_all(k5.join("app-state")).unwrap();
    std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(k5.join("k2.db"), b"db").unwrap();
    std::os::unix::fs::symlink(&k5, home.join(".k2")).unwrap();
    home
}

fn run_with(home: &Path, kc: &MemKeychain, code: &Code, stored: &Stored, crash: &dyn Crash, asked: &Cell<u32>) -> Result<Done, Refusal> {
    let confirm = || {
        asked.set(asked.get() + 1);
        Ok::<(), String>(())
    };
    run(&Deps { real_home: home, uid: uid(), code, keychain: kc, stored, confirm: &confirm, crash, now: NOW })
}

fn go(home: &Path) -> Result<Done, Refusal> {
    run_with(home, &MemKeychain::new(), &Code(false), &Stored::clean(), &NoCrash, &Cell::new(0))
}

fn is_moved_back(home: &Path) {
    let k2 = home.join(".k2");
    let m = std::fs::symlink_metadata(&k2).unwrap();
    assert!(m.is_dir() && !m.file_type().is_symlink(), "~/.k2 is a real folder");
    assert_eq!(std::fs::read(k2.join("k2.db")).unwrap(), b"db");
    assert!(std::fs::symlink_metadata(home.join(".k5")).is_err(), "no ~/.k5");
    assert_eq!(link_files(home).unwrap(), Vec::<PathBuf>::new());
    assert_eq!(layout(home), Ok(Layout::NotMoved));
}

fn unchanged(home: &Path) {
    assert_eq!(layout(home), Ok(Layout::Linked), "nothing changed");
}

#[test]
fn moves_back_after_the_person_confirms() {
    let home = moved_home();
    let asked = Cell::new(0);
    assert_eq!(run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &NoCrash, &asked), Ok(Done::MovedBack));
    assert_eq!(asked.get(), 1);
    is_moved_back(&home);
}

#[test]
fn not_confirmed_changes_nothing() {
    let home = moved_home();
    let no = || Err::<(), String>("Not confirmed".to_string());
    let stored = Stored::clean();
    let r = run(&Deps { real_home: &home, uid: uid(), code: &Code(false), keychain: &MemKeychain::new(), stored: &stored, confirm: &no, crash: &NoCrash, now: NOW });
    assert!(matches!(r, Err(Refusal::NotConfirmed(_))), "{r:?}");
    assert!(!stored.rolled.get(), "nothing rolled back before the person confirmed");
    unchanged(&home);
}

/// Every fact is checked again under the lock after the person's step: a
/// K5 vault item or an open ~/.k5 that appears meanwhile refuses.
#[test]
fn facts_that_change_while_the_person_is_asked_refuse() {
    let home = moved_home();
    let kc = MemKeychain::new();
    let add_item = || {
        kc.put_foreign(crate::k5_bridge::restore::K5_VAULT_SERVICE, "kek", b"x");
        Ok::<(), String>(())
    };
    let stored = Stored::clean();
    let r = run(&Deps { real_home: &home, uid: uid(), code: &Code(false), keychain: &kc, stored: &stored, confirm: &add_item, crash: &NoCrash, now: NOW });
    assert!(matches!(r, Err(Refusal::Facts(_))), "{r:?}");
    assert!(!stored.rolled.get());
    unchanged(&home);
    let k5 = home.join(".k5");
    let open_up = || {
        std::fs::set_permissions(&k5, std::fs::Permissions::from_mode(0o777)).unwrap();
        Ok::<(), String>(())
    };
    let r = run(&Deps { real_home: &home, uid: uid(), code: &Code(false), keychain: &MemKeychain::new(), stored: &stored, confirm: &open_up, crash: &NoCrash, now: NOW });
    assert!(matches!(r, Err(Refusal::Facts(_))), "{r:?}");
    unchanged(&home);
}

// (i): ~/.k5 a real, private folder of this user's; ~/.k2 a link to exactly it.

#[test]
fn refuses_a_k5_that_is_a_link() {
    let home = moved_home();
    let real = home.join("elsewhere");
    std::fs::rename(home.join(".k5"), &real).unwrap();
    std::os::unix::fs::symlink(&real, home.join(".k5")).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    assert!(is_link(&home.join(".k5")) && is_link(&home.join(".k2")));
}

#[test]
fn refuses_a_k5_others_can_write() {
    for mode in [0o720, 0o702, 0o777] {
        let home = moved_home();
        std::fs::set_permissions(home.join(".k5"), std::fs::Permissions::from_mode(mode)).unwrap();
        assert!(matches!(go(&home), Err(Refusal::Facts(_))), "{mode:o}");
        unchanged(&home);
    }
}

#[test]
fn refuses_a_link_that_points_anywhere_else() {
    let home = moved_home();
    std::fs::remove_file(home.join(".k2")).unwrap();
    std::os::unix::fs::symlink(home.join(".k5").join("app-state"), home.join(".k2")).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    // A relative spelling isn't exactly ~/.k5 either.
    std::fs::remove_file(home.join(".k2")).unwrap();
    std::os::unix::fs::symlink(".k5", home.join(".k2")).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    assert!(is_link(&home.join(".k2")));
}

// The other conditions.

#[test]
fn refuses_while_something_holds_the_lock() {
    let home = moved_home();
    let held = crate::k5_bridge::restore::hold_lock(&home.join(".k2").join("daemon.lock")).unwrap();
    assert_eq!(go(&home), Err(Refusal::Held));
    assert!(offer(&home, uid(), &Code(false), &MemKeychain::new()).is_err());
    drop(held);
    unchanged(&home);
    assert_eq!(offer(&home, uid(), &Code(false), &MemKeychain::new()), Ok(()));
}

#[test]
fn refuses_with_a_k5_vault_item_or_a_commit() {
    let home = moved_home();
    let kc = MemKeychain::new();
    kc.put_foreign(crate::k5_bridge::restore::K5_VAULT_SERVICE, "kek.next", b"x");
    let asked = Cell::new(0);
    assert!(matches!(run_with(&home, &kc, &Code(false), &Stored::clean(), &NoCrash, &asked), Err(Refusal::Facts(_))));
    // A valid marker (its owner K5's daemon): committed.
    let body = br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/Applications/K5.app/Contents/MacOS/k5-daemon"}}"#;
    std::fs::write(home.join(".k5").join(crate::takeover_marker::MARKER_FILE), body).unwrap();
    assert!(matches!(run_with(&home, &MemKeychain::new(), &Code(true), &Stored::clean(), &NoCrash, &asked), Err(Refusal::Facts(_))));
    // The same marker whose owner isn't K5's daemon commits nothing.
    assert_eq!(run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &NoCrash, &asked), Ok(Done::MovedBack));
}

/// Fail closed (the Steward's v2.4 review): a marker that can't be read
/// refuses; only "no marker" is "not committed".
#[test]
fn an_unreadable_marker_refuses() {
    let home = moved_home();
    let at = home.join(".k5").join(crate::takeover_marker::MARKER_FILE);
    std::fs::write(&at, b"\x00 not a marker").unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    unchanged(&home);
    // A link where the marker goes.
    std::fs::remove_file(&at).unwrap();
    std::os::unix::fs::symlink("/dev/null", &at).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    unchanged(&home);
    std::fs::remove_file(&at).unwrap();
    assert_eq!(go(&home), Ok(Done::MovedBack));
}

/// On Linux a K5 installed in the person's home never passes the marker's
/// owner rule, so K5 committed and quit shows as an unconfirmed move: K5's
/// own move journal saying "done" refuses Move back.
#[test]
fn k5_committed_and_quit_refuses_by_its_move_journal() {
    use crate::home_move::{write_record, MoveRecord, Phase};
    let rec = |phase| MoveRecord {
        schema: 1,
        phase,
        from: PathBuf::from("/h/.k2"),
        to: PathBuf::from("/h/.k5"),
        by: "K5 0.47.0".into(),
        started_ms: 1,
        updated_ms: 2,
        fresh: false,
    };
    let home = moved_home();
    write_record(&home.join(".k5"), &rec(Phase::Done)).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    unchanged(&home);
    // A journal that can't be read refuses too.
    std::fs::write(crate::home_move::journal_path(&home.join(".k5")), b"{").unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    unchanged(&home);
    // Not finished (the marker never came): Move back may run.
    write_record(&home.join(".k5"), &rec(Phase::Rewritten)).unwrap();
    assert_eq!(go(&home), Ok(Done::MovedBack));
}

// (ii): the link file's name is taken exclusively.

#[test]
fn the_link_name_must_not_exist() {
    let home = moved_home();
    std::fs::write(home.join(format!("{LINK_PREFIX}{NOW}")), b"someone's").unwrap();
    assert!(matches!(go(&home), Err(Refusal::Step(_))));
    unchanged(&home);
    assert_eq!(std::fs::read(home.join(format!("{LINK_PREFIX}{NOW}"))).unwrap(), b"someone's");
}

#[test]
fn rename_excl_never_replaces() {
    let d = std::env::temp_dir().join(format!("k5-rename-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(d.join("a")).unwrap();
    std::fs::create_dir_all(d.join("b")).unwrap();
    assert!(rename_excl(&d.join("a"), &d.join("b")).is_err());
    std::fs::write(d.join("f"), b"1").unwrap();
    std::fs::write(d.join("g"), b"2").unwrap();
    assert!(rename_excl(&d.join("f"), &d.join("g")).is_err());
    assert_eq!(std::fs::read(d.join("g")).unwrap(), b"2");
    rename_excl(&d.join("f"), &d.join("h")).unwrap();
}

// The crash rows.

#[test]
fn crash_after_a_resumes_after_the_facts_and_the_person_again() {
    let home = moved_home();
    let asked = Cell::new(0);
    let r = run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &StopAfter(Step::A), &asked);
    assert!(matches!(r, Err(Refusal::Step(_))), "{r:?}");
    let link = home.join(format!("{LINK_PREFIX}{NOW}"));
    assert_eq!(layout(&home), Ok(Layout::AfterA { link_file: link.clone() }));
    // K2 doesn't start there: ~/.k2 is missing beside K5's folder.
    assert!(matches!(
        crate::k5_bridge::pending::first_check_in(Some(&home), &Code(false), uid()),
        crate::k5_bridge::pending::FirstCheck::Unconfirmed(_)
    ));
    assert_eq!(run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &NoCrash, &asked), Ok(Done::Resumed));
    assert_eq!(asked.get(), 2, "the person is asked again on resume");
    is_moved_back(&home);
}

#[test]
fn a_resume_rechecks_the_facts() {
    let home = moved_home();
    let asked = Cell::new(0);
    let _ = run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &StopAfter(Step::A), &asked);
    std::fs::set_permissions(home.join(".k5"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    std::fs::set_permissions(home.join(".k5"), std::fs::Permissions::from_mode(0o700)).unwrap();
    // A second link file: which one is the move's isn't certain.
    std::os::unix::fs::symlink(home.join(".k5"), home.join(format!("{LINK_PREFIX}{}", NOW + 1))).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    std::fs::remove_file(home.join(format!("{LINK_PREFIX}{}", NOW + 1))).unwrap();
    let kc = MemKeychain::new();
    kc.put_foreign(crate::k5_bridge::restore::K5_VAULT_SERVICE, "kek", b"x");
    assert!(matches!(run_with(&home, &kc, &Code(false), &Stored::clean(), &NoCrash, &asked), Err(Refusal::Facts(_))));
    assert_eq!(go(&home), Ok(Done::Resumed));
}

#[test]
fn crash_after_b_leaves_a_dangling_link_the_next_start_removes() {
    let home = moved_home();
    let r = run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &StopAfter(Step::B), &Cell::new(0));
    assert!(matches!(r, Err(Refusal::Step(_))), "{r:?}");
    let link = home.join(format!("{LINK_PREFIX}{NOW}"));
    assert_eq!(layout(&home), Ok(Layout::AfterB { stray: vec![link.clone()] }));
    // K2 starts normally there.
    assert_eq!(crate::k5_bridge::pending::first_check_in(Some(&home), &Code(false), uid()), crate::k5_bridge::pending::FirstCheck::Go);
    assert_eq!(clean_stray(&home), Ok(1));
    is_moved_back(&home);
    assert_eq!(clean_stray(&home), Ok(0));
}

#[test]
fn clean_stray_leaves_other_files_alone() {
    let home = moved_home();
    assert_eq!(clean_stray(&home), Ok(0), "nothing while ~/.k2 is the link");
    assert_eq!(go(&home), Ok(Done::MovedBack));
    // A person's own file with a similar name, and a link elsewhere.
    std::fs::write(home.join(format!("{LINK_PREFIX}123")), b"mine").unwrap();
    std::os::unix::fs::symlink("/tmp", home.join(format!("{LINK_PREFIX}124"))).unwrap();
    std::os::unix::fs::symlink(home.join(".k5"), home.join(format!("{LINK_PREFIX}12x"))).unwrap();
    assert_eq!(clean_stray(&home), Ok(0));
    assert!(home.join(format!("{LINK_PREFIX}123")).exists());
}

// Q19: the stored paths.

#[test]
fn q19_a_faked_move_with_no_journal_and_no_k5_rows_moves_back() {
    let home = moved_home();
    let stored = Stored::clean();
    assert_eq!(run_with(&home, &MemKeychain::new(), &Code(false), &stored, &NoCrash, &Cell::new(0)), Ok(Done::MovedBack));
    assert!(stored.rolled.get());
    is_moved_back(&home);
}

#[test]
fn q19_a_real_move_with_its_journal_lost_is_refused_and_points_to_k5() {
    for journal in [Journal::NoJournal, Journal::Unreadable("truncated".into())] {
        let home = moved_home();
        let stored = Stored { journal, rows: Cell::new(17), after_rollback: 17, rolled: Cell::new(false) };
        match run_with(&home, &MemKeychain::new(), &Code(false), &stored, &NoCrash, &Cell::new(0)) {
            Err(Refusal::StoredPaths(why)) => assert!(why.contains("open K5") && why.contains("download K5"), "{why}"),
            r => panic!("{r:?}"),
        }
        unchanged(&home);
    }
}

#[test]
fn q19_the_rollback_then_move_back() {
    let home = moved_home();
    let stored = Stored { journal: Journal::RolledBack, rows: Cell::new(17), after_rollback: 0, rolled: Cell::new(false) };
    assert_eq!(run_with(&home, &MemKeychain::new(), &Code(false), &stored, &NoCrash, &Cell::new(0)), Ok(Done::MovedBack));
    assert_eq!(stored.rows.get(), 0);
    is_moved_back(&home);
    // A rollback that leaves rows naming ~/.k5 refuses.
    let home = moved_home();
    let stored = Stored { journal: Journal::RolledBack, rows: Cell::new(17), after_rollback: 2, rolled: Cell::new(false) };
    assert!(matches!(run_with(&home, &MemKeychain::new(), &Code(false), &stored, &NoCrash, &Cell::new(0)), Err(Refusal::StoredPaths(_))));
    unchanged(&home);
}

#[test]
fn refuses_when_the_handoff_file_says_committed() {
    // The handoff file lives outside the home's K2/K5 folders (K5's
    // journal folder), under this test's temporary home.
    let home = moved_home();
    let p = crate::k5_bridge::handoff::handoff_path(&home).unwrap();
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::set_permissions(p.parent().unwrap(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&p, br#"{"v":1,"session_sha":"","state":"committed"}"#).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(go(&home), Err(Refusal::Facts(_))));
    unchanged(&home);
    std::fs::write(&p, br#"{"v":1,"session_sha":"","state":"aborted"}"#).unwrap();
    assert_eq!(go(&home), Ok(Done::MovedBack));
}

// The move lock (the Steward's shape A, 12-02).

/// Whether some holder has the move lock (asked through another open).
fn move_lock_taken(home: &Path) -> bool {
    let f = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(crate::home_move::move_lock_path(home)).unwrap();
    match f.try_lock() {
        Ok(()) => {
            f.unlock().unwrap();
            false
        }
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(e)) => panic!("{e}"),
    }
}

/// Looks at the locks right after (a), and can make (b)'s rename fail
/// every time.
struct Probe {
    home: PathBuf,
    fail_b: bool,
    /// Make a new ~/.k2 right after (a), as something else might.
    make_k2_after_a: bool,
    /// (move lock held, daemon.lock free) after (a).
    seen: Cell<Option<(bool, bool)>>,
}

impl Crash for Probe {
    fn after(&self, step: Step) -> Result<(), String> {
        if step == Step::A {
            let free = crate::k5_bridge::restore::hold_lock(&lock_path(&self.home)).is_ok();
            self.seen.set(Some((move_lock_taken(&self.home), free)));
            if self.make_k2_after_a {
                fs::create_dir_all(self.home.join(".k2")).unwrap();
            }
        }
        Ok(())
    }
    fn rename_error(&self, step: Step) -> Option<std::io::Error> {
        (self.fail_b && step == Step::B).then(|| std::io::Error::from(std::io::ErrorKind::ResourceBusy))
    }
}

#[test]
fn the_steps_hold_the_move_lock_and_leave_daemon_lock_free() {
    let home = moved_home();
    let p = Probe { home: home.clone(), fail_b: false, make_k2_after_a: false, seen: Cell::new(None) };
    assert_eq!(run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &p, &Cell::new(0)), Ok(Done::MovedBack));
    assert_eq!(p.seen.get(), Some((true, true)), "after (a): the move lock held, daemon.lock free");
    assert!(!move_lock_taken(&home), "let go when done");
    is_moved_back(&home);
}

#[test]
fn a_held_move_lock_refuses_and_changes_nothing() {
    let home = moved_home();
    let other = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(crate::home_move::move_lock_path(&home)).unwrap();
    other.try_lock().unwrap();
    assert_eq!(go(&home), Err(Refusal::Busy), "the move lock held is 'busy', not 'K5 is running'");
    unchanged(&home);
    drop(other);
    assert_eq!(go(&home), Ok(Done::MovedBack));
    is_moved_back(&home);
}

#[test]
fn a_b_that_keeps_failing_undoes_a_and_the_home_is_as_it_was() {
    let home = moved_home();
    let p = Probe { home: home.clone(), fail_b: true, make_k2_after_a: false, seen: Cell::new(None) };
    let r = run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &p, &Cell::new(0));
    let Err(Refusal::Step(why)) = r else { panic!("{r:?}") };
    assert!(why.contains("(b)") && why.contains("undone"), "{why}");
    unchanged(&home);
    assert_eq!(link_files(&home).unwrap(), Vec::<PathBuf>::new(), "no link file left");
    assert!(!move_lock_taken(&home));
    assert_eq!(go(&home), Ok(Done::MovedBack), "Move back can run again");
    is_moved_back(&home);
}

/// The Steward's S5: something makes a new ~/.k2 between (a) and (b). (b)
/// and its undo both fail; the message says what happened, and K2's first
/// check won't start on that stub: K2's data is in ~/.k5 behind the link file.
#[test]
fn a_new_k2_made_mid_way_is_never_booted_on() {
    let home = moved_home();
    let p = Probe { home: home.clone(), fail_b: false, make_k2_after_a: true, seen: Cell::new(None) };
    let r = run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &p, &Cell::new(0));
    let Err(Refusal::Step(why)) = r else { panic!("{r:?}") };
    assert!(why.contains("something made a new") && why.contains("won't start"), "{why}");
    assert!(!why.contains("finishes from there"), "{why}");
    match super::super::moved::decide(&home, &Code(false), uid()) {
        super::super::moved::Home::Unconfirmed { why } => assert!(why.contains("a Move back stopped part-way"), "{why}"),
        other => panic!("K2 would start on the stub: {other:?}"),
    }
}

/// Around (c): the link file removed by something else right after (b), or
/// (c) failing with another error.
struct AtC {
    home: PathBuf,
    drop_link_after_b: bool,
    fail_c: bool,
}

impl Crash for AtC {
    fn after(&self, step: Step) -> Result<(), String> {
        if step == Step::B && self.drop_link_after_b {
            for l in link_files(&self.home).unwrap() {
                fs::remove_file(l).unwrap();
            }
        }
        Ok(())
    }
    fn rename_error(&self, step: Step) -> Option<std::io::Error> {
        (self.fail_c && step == Step::C).then(|| std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    }
}

/// The Steward (12-03): (c) finding its link file already gone is done,
/// and the home is the moved-back home.
#[test]
fn c_with_the_link_file_already_gone_is_done() {
    let home = moved_home();
    let c = AtC { home: home.clone(), drop_link_after_b: true, fail_c: false };
    assert_eq!(run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &c, &Cell::new(0)), Ok(Done::MovedBack));
    is_moved_back(&home);
}

/// Any other error in (c) still fails it (exit 5 in the daemon's mode).
#[test]
fn c_with_another_error_still_fails() {
    let home = moved_home();
    let c = AtC { home: home.clone(), drop_link_after_b: false, fail_c: true };
    let r = run_with(&home, &MemKeychain::new(), &Code(false), &Stored::clean(), &c, &Cell::new(0));
    let Err(Refusal::Step(why)) = r else { panic!("{r:?}") };
    assert!(why.starts_with("(c)"), "{why}");
    assert!(matches!(layout(&home), Ok(Layout::AfterB { .. })), "moved back, the link file left for K2's next start");
}
