//! K5's boot step and its undo on Windows (the Steward's shape A, 12-02),
//! with real junctions and real open files, and the daemon's own docs
//! store as the boot passes it: a failed move leaves ~/.k2 as it was with
//! no journal and no ~/.k5 beside it, so K5 keeps booting on ~/.k2 and its
//! next start moves it; a failed undo puts the link and the marker back.
//! (Here, not in k2-core: k2-core's lib tests don't build on Windows.)

use std::path::{Path, PathBuf};
use std::time::Instant;

use k2_core::home_move::{FixedHomeNames, HomeMarker, MoveRecord, SystemEnv};
use k2_core::home_rewrite::{at_boot_in, rollback_home_move, Boot, BootMove, NoCrash};

const DOCS: &crate::docs::home_move::DocsStore = &crate::docs::home_move::DocsStore;

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("k5-winrewrite-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(p.join(".k2")).unwrap();
    std::fs::write(p.join(".k2").join("notes.txt"), b"notes").unwrap();
    p
}

fn k5() -> FixedHomeNames {
    FixedHomeNames { moves: true, new: ".k5".into(), old: ".k2".into() }
}

fn boot(user: &Path) -> Result<BootMove, String> {
    at_boot_in(user, &k5(), &SystemEnv, "K5 test", &Boot { extra: &[DOCS], before_rewrite: &|_| {}, cp: &NoCrash })
}

struct FileMarker;
impl HomeMarker for FileMarker {
    fn write_moved(&self, real_home: &Path, _record: &MoveRecord) -> std::io::Result<()> {
        std::fs::write(real_home.join(k2_core::takeover_marker::MARKER_FILE), b"{}")
    }
    fn remove(&self, real_home: &Path) -> std::io::Result<()> {
        match std::fs::remove_file(real_home.join(k2_core::takeover_marker::MARKER_FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

fn is_link(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink())
}

fn is_real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

fn cleanup(user: &Path) {
    let _ = k2_core::home_move::remove_dir_link(&user.join(".k2"));
    std::fs::remove_dir_all(user).unwrap();
}

#[test]
fn a_boot_move_that_cant_rename_leaves_k2_as_it_was_and_the_next_boot_moves_it() {
    let user = tmp("boot-held");
    let held = std::fs::File::open(user.join(".k2").join("notes.txt")).unwrap();
    let t = Instant::now();
    let err = boot(&user).expect_err("Windows refuses the rename");
    assert!(t.elapsed().as_secs_f32() >= 3.0, "tried for about three seconds");
    assert!(err.contains("nothing was moved") && err.contains("the journal was removed"), "{err}");
    assert!(is_real_dir(&user.join(".k2")), "~/.k2 is still the real home: K5 boots on it");
    assert!(std::fs::symlink_metadata(user.join(".k5")).is_err(), "no fresh ~/.k5 beside it (never BothReal)");
    assert_eq!(k2_core::home_move::read_record(&user.join(".k2")).unwrap(), None, "no 'planned' journal left");
    assert_eq!(std::fs::read(user.join(".k2").join("notes.txt")).unwrap(), b"notes");
    drop(held);
    let BootMove::Moved { home, .. } = boot(&user).expect("the next boot moves it") else { panic!("moved") };
    assert_eq!(home, user.join(".k5"));
    assert!(is_link(&user.join(".k2")), "~/.k2 is a junction now");
    assert_eq!(std::fs::read(user.join(".k2").join("notes.txt")).unwrap(), b"notes");
    cleanup(&user);
}

#[test]
fn k5s_undo_that_cant_rename_puts_the_link_and_the_marker_back_then_finishes() {
    let user = tmp("undo-held");
    assert!(matches!(boot(&user).expect("moved"), BootMove::Moved { .. }));
    let marker = user.join(".k5").join(k2_core::takeover_marker::MARKER_FILE);
    std::fs::write(&marker, b"{\"m\":1}").unwrap();
    let held = std::fs::File::open(user.join(".k5").join("notes.txt")).unwrap();
    let t = Instant::now();
    let err = rollback_home_move(&user, &k5(), &SystemEnv, &[DOCS], &FileMarker).expect_err("Windows refuses the rename");
    assert!(t.elapsed().as_secs_f32() >= 3.0, "tried for about three seconds");
    assert!(err.contains("links to") && err.contains("the marker is back"), "{err}");
    assert!(is_link(&user.join(".k2")), "~/.k2 links to ~/.k5 again");
    assert_eq!(std::fs::read(&marker).unwrap(), b"{\"m\":1}");
    drop(held);
    rollback_home_move(&user, &k5(), &SystemEnv, &[DOCS], &FileMarker).expect("with nothing open the undo finishes");
    assert!(is_real_dir(&user.join(".k2")));
    assert!(std::fs::symlink_metadata(user.join(".k5")).is_err());
    assert_eq!(std::fs::read(user.join(".k2").join("notes.txt")).unwrap(), b"notes");
    cleanup(&user);
}
