//! The home move and its undo on Windows (the Steward's shape A, 12-02),
//! with real NTFS junctions and real open files. Windows refuses to rename
//! a folder while any file inside it is open. With nothing open, the move
//! and the undo finish. With a file held open inside (as an antivirus scan,
//! the search indexer or an Explorer window would), each rename is tried
//! for about three seconds and the home is left exactly as it was.

use super::*;
use std::time::Instant;

fn tmp_home(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("k5-winmove-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&p).expect("temp home");
    p
}

fn k5() -> FixedHomeNames {
    FixedHomeNames { moves: true, new: ".k5".into(), old: ".k2".into() }
}

fn seed_old_home(home: &Path) -> PathBuf {
    let old = home.join(".k2");
    fs::create_dir_all(old.join("logs")).unwrap();
    fs::write(old.join("k2.db"), b"dbdb").unwrap();
    fs::write(old.join("logs").join("daemon.log"), b"log").unwrap();
    old
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// `link` is a junction (or directory link) whose target is `target`.
fn links_to(link: &Path, target: &Path) -> bool {
    match (fs::symlink_metadata(link), fs::read_link(link)) {
        (Ok(m), Ok(t)) => m.file_type().is_symlink() && points_at(link, &t, target),
        _ => false,
    }
}

fn assert_untouched(home: &Path) {
    let old = home.join(".k2");
    assert!(is_real_dir(&old), "~/.k2 is still the real home");
    assert!(fs::symlink_metadata(home.join(".k5")).is_err(), "no ~/.k5 beside it");
    assert_eq!(fs::read(old.join("k2.db")).unwrap(), b"dbdb");
}

fn assert_moved(home: &Path) {
    let (old, new) = (home.join(".k2"), home.join(".k5"));
    assert!(is_real_dir(&new), "~/.k5 is the real home");
    assert!(links_to(&old, &new), "~/.k2 is a junction to ~/.k5");
    assert_eq!(fs::read(old.join("k2.db")).unwrap(), b"dbdb", "the old path reaches the data");
}

struct FileMarker;
/// The marker as a file in the home (none in a build without the bridge).
impl HomeMarker for FileMarker {
    fn write_moved(&self, real_home: &Path, _record: &MoveRecord) -> io::Result<()> {
        match marker_file_name() {
            Some(name) => fs::write(real_home.join(name), b"{}"),
            None => Ok(()),
        }
    }
    fn remove(&self, real_home: &Path) -> io::Result<()> {
        let Some(name) = marker_file_name() else { return Ok(()) };
        match fs::remove_file(real_home.join(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

fn cleanup(home: &Path) {
    let _ = remove_dir_link(&home.join(".k2"));
    fs::remove_dir_all(home).unwrap();
}

#[test]
fn with_nothing_open_the_move_and_its_undo_finish() {
    let home = tmp_home("free");
    seed_old_home(&home);
    let run = run_move_at(&home, &k5(), &SystemEnv, "K5 test").expect("the move runs");
    assert!(matches!(run.outcome, MoveOutcome::Moved(_)), "{:?}", run.outcome);
    drop(run);
    assert_moved(&home);
    assert_eq!(read_record(&home.join(".k5")).unwrap().map(|r| r.phase), Some(Phase::Linked));
    rollback_move_at(&home, &k5(), &SystemEnv, &FileMarker).expect("the undo runs");
    assert_untouched(&home);
    cleanup(&home);
}

#[test]
fn with_a_file_open_inside_the_move_is_tried_then_the_home_is_as_it_was() {
    let home = tmp_home("held");
    let old = seed_old_home(&home);
    let held = fs::File::open(old.join("k2.db")).unwrap();
    let t = Instant::now();
    let text = run_move_at(&home, &k5(), &SystemEnv, "K5 test").expect_err("Windows refuses the rename").to_string();
    let secs = t.elapsed().as_secs_f32();
    assert!(secs >= 3.0, "tried for about three seconds, not {secs}s");
    assert!(text.contains("nothing was moved") && text.contains("the journal was removed"), "{text}");
    assert_untouched(&home);
    assert_eq!(read_record(&old).unwrap(), None, "no 'planned' journal for K5's next boot to find");
    assert!(!old.join("run").exists(), "the journal's folders the move made are gone");
    assert!(!old.join("daemon.lock").exists(), "the proof's empty lock file is gone");
    // Every brand's home is the folder named HOME_DIR_NAME (`.k2`), a real
    // folder here: K5 keeps booting on it, and nothing made a ~/.k5 beside
    // it, so the next start can move it (never BothReal).
    assert_eq!(crate::paths::HOME_DIR_NAME, ".k2");
    drop(held);
    let run = run_move_at(&home, &k5(), &SystemEnv, "K5 test").expect("the next start moves it");
    assert!(matches!(run.outcome, MoveOutcome::Moved(_)), "{:?}", run.outcome);
    drop(run);
    assert_moved(&home);
    cleanup(&home);
}

#[cfg(any(k2_bridge_serve, k2_bridge_receive))]
#[test]
fn with_a_file_open_inside_the_undo_is_tried_then_the_link_and_marker_are_back() {
    let home = tmp_home("undo-held");
    seed_old_home(&home);
    drop(run_move_at(&home, &k5(), &SystemEnv, "K5 test").expect("the move runs"));
    let new = home.join(".k5");
    let marker = new.join(crate::takeover_marker::MARKER_FILE);
    fs::write(&marker, b"{\"m\":1}").unwrap();
    let held = fs::File::open(new.join("k2.db")).unwrap();
    let t = Instant::now();
    let text = rollback_move_at(&home, &k5(), &SystemEnv, &FileMarker).expect_err("Windows refuses the rename").to_string();
    let secs = t.elapsed().as_secs_f32();
    assert!(secs >= 3.0, "tried for about three seconds, not {secs}s");
    assert!(text.contains("links to") && text.contains("the marker is back"), "{text}");
    assert_moved(&home);
    assert_eq!(fs::read(&marker).unwrap(), b"{\"m\":1}", "the marker's bytes are back");
    assert!(read_record(&new).unwrap().is_some(), "the move's journal stays: the move is whole");
    drop(held);
    rollback_move_at(&home, &k5(), &SystemEnv, &FileMarker).expect("with nothing open the undo finishes");
    assert_untouched(&home);
    cleanup(&home);
}

/// The Steward's S1 on Windows: a move lock this process already holds
/// (K5's daemon from its boot) is shared by its own move whatever the
/// spelling of the home: letter case, a `\\?\` prefix, a trailing `\`.
#[test]
fn a_move_lock_held_in_this_process_is_shared_however_the_home_is_spelled() {
    let home = tmp_home("shared");
    let plain = home.to_string_lossy().into_owned();
    for spelled in [plain.to_uppercase(), format!(r"\\?\{plain}"), format!(r"{plain}\")] {
        seed_old_home(&home);
        let boot = lock_move(Path::new(&spelled), Duration::ZERO).unwrap_or_else(|e| panic!("{spelled}: {e}"));
        let t = Instant::now();
        let run = run_move_at(&home, &k5(), &SystemEnv, "K5 test").expect("runs");
        assert!(matches!(run.outcome, MoveOutcome::Moved(_)), "{spelled}: {:?}", run.outcome);
        assert!(t.elapsed() < MOVER_WAIT, "{spelled}: no wait on its own lock");
        drop(run);
        drop(boot);
        rollback_move_at(&home, &k5(), &SystemEnv, &FileMarker).expect("undo");
        fs::remove_dir_all(home.join(".k2")).unwrap();
    }
    fs::remove_dir_all(&home).unwrap();
}
