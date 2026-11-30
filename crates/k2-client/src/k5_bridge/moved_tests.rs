//! Steward L3 M1 and M3: a marker counts only when the facts agree; a file
//! alone never stops K2 for good; K2 never adopts ~/.k5.

use super::*;
use crate::takeover_marker::{write_marker, MarkerRecord};

#[cfg(not(windows))]
const K5D: &str = "/Applications/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k5-daemon";
/// An absolute path on Windows (the marker's owner must be one).
#[cfg(windows)]
const K5D: &str = r"C:\Program Files\K5\k5-daemon.exe";

/// Passes only K5D (a stand-in for the signature check).
struct Code;
impl CodeCheck for Code {
    fn satisfies(&self, path: &Path, req: &str) -> Result<bool, String> {
        assert_eq!(req, developer_id_requirement(K5_DAEMON_ID));
        Ok(path == Path::new(K5D))
    }
}

fn uid() -> u32 {
    own_uid()
}

fn tmp() -> PathBuf {
    let d = std::env::temp_dir().join(format!("k5-moved-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn marker(dir: &Path, owner: &str) {
    write_marker(
        dir,
        &MarkerRecord {
            owner_binary: owner.into(),
            owner_kind: "macos-app".into(),
            owner_id: "dev.k5.app".into(),
            moved_from: dir.join("../.k2"),
            moved_at: 1,
            by_version: "0.47.0".into(),
        },
    )
    .unwrap();
}

#[cfg(unix)]
fn private(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// A home K5 really moved: ~/.k2 a link into a private ~/.k5 with a marker
/// naming K5's daemon.
#[cfg(unix)]
fn moved_home(owner: &str) -> PathBuf {
    let h = tmp();
    let k5 = h.join(".k5");
    std::fs::create_dir_all(&k5).unwrap();
    private(&k5);
    std::os::unix::fs::symlink(&k5, h.join(".k2")).unwrap();
    marker(&k5, owner);
    h
}

#[cfg(unix)]
#[test]
fn a_real_move_counts() {
    let h = moved_home(K5D);
    assert!(matches!(decide(&h, &Code, uid()), Home::Moved { .. }));
}

/// M1: a forged marker in K2's own real folder (or in a ~/.k5 beside it)
/// changes nothing: K2 starts as always.
#[test]
fn a_marker_in_a_real_k2_folder_is_ignored() {
    let h = tmp();
    std::fs::create_dir_all(h.join(".k2")).unwrap();
    marker(&h.join(".k2"), K5D);
    std::fs::create_dir_all(h.join(".k5")).unwrap();
    marker(&h.join(".k5"), K5D);
    match decide(&h, &Code, uid()) {
        Home::Normal { note: Some(n) } => assert!(n.contains("ignored"), "{n}"),
        other => panic!("{other:?}"),
    }
}

/// M1: a moved home whose marker names a missing or lookalike program, or
/// has no marker: K5's folder, unconfirmed (start nothing, change nothing),
/// never Moved.
#[cfg(unix)]
#[test]
fn an_unconfirmed_owner_is_never_moved() {
    for owner in ["/nonexistent/k5-daemon", "/tmp/K5.app/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k5-daemon", "/usr/bin/true"] {
        let h = moved_home(owner);
        assert!(matches!(decide(&h, &Code, uid()), Home::Unconfirmed { .. }), "{owner}");
    }
    let h = moved_home(K5D);
    std::fs::remove_file(h.join(".k5").join(MARKER_FILE)).unwrap();
    assert!(matches!(decide(&h, &Code, uid()), Home::Unconfirmed { .. }), "no marker");
    // A marker that is a link to a good one: not read.
    let h = moved_home(K5D);
    let elsewhere = tmp();
    marker(&elsewhere, K5D);
    std::fs::remove_file(h.join(".k5").join(MARKER_FILE)).unwrap();
    std::os::unix::fs::symlink(elsewhere.join(MARKER_FILE), h.join(".k5").join(MARKER_FILE)).unwrap();
    assert!(matches!(decide(&h, &Code, uid()), Home::Unconfirmed { .. }), "a linked marker");
}

/// The moved folder must be private and this user's.
#[cfg(unix)]
#[test]
fn a_shared_k5_folder_is_unconfirmed() {
    use std::os::unix::fs::PermissionsExt;
    let h = moved_home(K5D);
    std::fs::set_permissions(h.join(".k5"), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(matches!(decide(&h, &Code, uid()), Home::Unconfirmed { .. }));
    let h = moved_home(K5D);
    assert!(matches!(decide(&h, &Code, uid() + 1), Home::Unconfirmed { .. }), "another owner");
}

/// M3: K2 never adopts ~/.k5. No ~/.k2 beside a ~/.k5 folder: unconfirmed
/// (start nothing), never a home to run on, and nothing is made or linked.
#[test]
fn no_k2_beside_k5_is_never_adopted() {
    let h = tmp();
    std::fs::create_dir_all(h.join(".k5")).unwrap();
    assert!(matches!(decide(&h, &Code, uid()), Home::Unconfirmed { .. }));
    assert!(std::fs::symlink_metadata(h.join(".k2")).is_err(), "nothing made");
}

/// A person's own link to another disk, and a fresh computer, are K2's.
#[cfg(unix)]
#[test]
fn other_links_and_fresh_homes_are_normal() {
    let h = tmp();
    let disk = tmp();
    std::os::unix::fs::symlink(&disk, h.join(".k2")).unwrap();
    assert_eq!(decide(&h, &Code, uid()), Home::Normal { note: None });
    let fresh = tmp();
    assert_eq!(decide(&fresh, &Code, uid()), Home::Normal { note: None });
}

#[cfg(unix)]
#[test]
fn the_brand_mark_check_wants_an_executable_k5_program() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmp();
    let mut mark = [0u8; 32];
    mark[..14].copy_from_slice(k2_brand::mark::BRAND_MARK_PREFIX.as_bytes());
    mark[14..16].copy_from_slice(b"k5");
    let p = d.join("k5-daemon");
    std::fs::write(&p, mark).unwrap();
    assert!(!BrandMarkCheck.satisfies(&p, "").unwrap(), "not executable");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    // On Linux a program this user owns never counts (only root's); a test
    // can't make a root-owned file, so the true case is checked elsewhere.
    #[cfg(target_os = "linux")]
    assert!(!BrandMarkCheck.satisfies(&p, "").unwrap() || unsafe { libc::geteuid() } == 0, "a user-owned program counted");
    #[cfg(not(target_os = "linux"))]
    assert!(BrandMarkCheck.satisfies(&p, "").unwrap());
    let k2 = d.join("k2-daemon");
    mark[14..16].copy_from_slice(b"k2");
    std::fs::write(&k2, mark).unwrap();
    std::fs::set_permissions(&k2, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!BrandMarkCheck.satisfies(&k2, "").unwrap());
    assert!(!BrandMarkCheck.satisfies(&d.join("missing"), "").unwrap());
}
