//! Move back on Windows (the Steward's shape A, 12-02), on a real junction
//! and real open files. With nothing open it finishes. With a file held
//! open inside `~/.k5` (as an antivirus scan or Explorer would), step (b)
//! is tried for about three seconds, then (a) is undone and the home is as
//! it was; Move back can run again once the file is closed.

use std::path::{Path, PathBuf};
use std::time::Instant;

use super::*;
use crate::home_move::{make_dir_link, LinkStyle};
use crate::k5_bridge::keychain::MemKeychain;

struct Code;
impl CodeCheck for Code {
    fn satisfies(&self, _p: &Path, _r: &str) -> Result<bool, String> {
        Ok(false)
    }
}

/// No stored rows name ~/.k5 (the stored paths have their own tests).
struct Stored;
impl StoredPaths for Stored {
    fn rollback(&self, _k5: &Path) -> Journal {
        Journal::NoJournal
    }
    fn rows_under_k5(&self, _k5: &Path) -> Result<usize, String> {
        Ok(0)
    }
}

/// A home as K5's move leaves it: a real ~/.k5 with K2's files, and ~/.k2
/// an NTFS junction to it. Under the temp folder (the profile's own, so
/// private to this user, as a home is).
fn moved_home(tag: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("k5-winback-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    let k5 = home.join(".k5");
    std::fs::create_dir_all(k5.join("app-state")).unwrap();
    std::fs::write(k5.join("k2.db"), b"db").unwrap();
    make_dir_link(&k5, &home.join(".k2"), LinkStyle::Junction).unwrap();
    home
}

fn go(home: &Path) -> Result<Done, Refusal> {
    let ok = || Ok::<(), String>(());
    run(&Deps {
        real_home: home,
        uid: super::super::moved::own_uid(),
        code: &Code,
        keychain: &MemKeychain::new(),
        stored: &Stored,
        confirm: &ok,
        crash: &NoCrash,
        now: 1_800_000_000,
    })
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

#[test]
fn with_nothing_open_move_back_finishes() {
    let home = moved_home("free");
    assert_eq!(layout(&home), Ok(Layout::Linked));
    assert_eq!(why_not(&facts(&home, super::super::moved::own_uid(), &Code, &MemKeychain::new())), Vec::<String>::new());
    assert_eq!(go(&home), Ok(Done::MovedBack));
    is_moved_back(&home);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn with_a_file_open_in_k5_b_is_tried_then_a_is_undone() {
    let home = moved_home("held");
    let held = std::fs::File::open(home.join(".k5").join("k2.db")).unwrap();
    let t = Instant::now();
    let r = go(&home);
    let secs = t.elapsed().as_secs_f32();
    let Err(Refusal::Step(why)) = r else { panic!("{r:?}") };
    assert!(why.contains("(b)") && why.contains("undone"), "{why}");
    assert!(secs >= 3.0, "tried for about three seconds, not {secs}s");
    assert_eq!(layout(&home), Ok(Layout::Linked), "the home is as it was");
    assert_eq!(link_files(&home).unwrap(), Vec::<PathBuf>::new(), "no link file left");
    drop(held);
    assert_eq!(go(&home), Ok(Done::MovedBack), "with the file closed Move back finishes");
    is_moved_back(&home);
    std::fs::remove_dir_all(&home).unwrap();
}

/// Around (c) on Windows: the link file (a junction) removed by something
/// else right after (b), or (c) failing with another error.
struct AtC {
    home: PathBuf,
    drop_link_after_b: bool,
    fail_c: bool,
}

impl Crash for AtC {
    fn after(&self, step: Step) -> Result<(), String> {
        if step == Step::B && self.drop_link_after_b {
            for l in link_files(&self.home).unwrap() {
                crate::home_move::remove_dir_link(&l).unwrap();
            }
        }
        Ok(())
    }
    fn rename_error(&self, step: Step) -> Option<std::io::Error> {
        (self.fail_c && step == Step::C).then(|| std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    }
}

fn go_with(home: &Path, crash: &dyn Crash) -> Result<Done, Refusal> {
    let ok = || Ok::<(), String>(());
    run(&Deps {
        real_home: home,
        uid: super::super::moved::own_uid(),
        code: &Code,
        keychain: &MemKeychain::new(),
        stored: &Stored,
        confirm: &ok,
        crash,
        now: 1_800_000_000,
    })
}

#[test]
fn c_with_the_link_file_already_gone_is_done() {
    let home = moved_home("c-gone");
    assert_eq!(go_with(&home, &AtC { home: home.clone(), drop_link_after_b: true, fail_c: false }), Ok(Done::MovedBack));
    is_moved_back(&home);
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn c_with_another_error_still_fails() {
    let home = moved_home("c-fail");
    let r = go_with(&home, &AtC { home: home.clone(), drop_link_after_b: false, fail_c: true });
    let Err(Refusal::Step(why)) = r else { panic!("{r:?}") };
    assert!(why.starts_with("(c)"), "{why}");
    assert!(matches!(layout(&home), Ok(Layout::AfterB { .. })), "moved back, the link file left for K2's next start");
    for l in link_files(&home).unwrap() {
        crate::home_move::remove_dir_link(&l).unwrap();
    }
    std::fs::remove_dir_all(&home).unwrap();
}
