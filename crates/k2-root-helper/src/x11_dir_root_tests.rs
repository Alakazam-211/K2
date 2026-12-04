//! `desktop x11-dir` (protocol 25) as real root, on the production context
//! (`Ctx::production()`: root `/`, real owners, root uid 0), against the real
//! path `/tmp/.X11-unix`. Run by `scripts/test/desktop-x11-dir-root.sh` only.
//!
//! Every row is `#[ignore]` and refuses to run (a panic, never a skip)
//! unless it is root inside the script's PRIVATE mount namespace, where
//! `/tmp` is a fresh tmpfs of its own holding the script's marker file. So
//! the box's own `/tmp` (and any X server's sockets in it) is never seen,
//! and the whole tmpfs goes with the namespace.
//!
//! Each row removes only the exact paths it made ([`MINE`]), inside that
//! tmpfs, and puts `/tmp` back to root:root 1777.
//!
//! What these rows show that the unit rows (`desktop_tests::x11_dir`) can't:
//! the fchown to root:root (a setgid `/tmp` of another group), the fchmod
//! under a 077 umask, and links, owners and modes as the kernel gives them to
//! root. Not here: `finish()`'s "the new folder belongs to uid …" refusal,
//! which needs another account to swap the folder in the window between the
//! helper's mkdir and its open (no deterministic way to hit it).

use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::Path;

use serde_json::Value;

use crate::ctx::Ctx;
use crate::desktop::x11_dir;

const X11: &str = "/tmp/.X11-unix";
/// The script writes this into the namespace's fresh tmpfs before the rows run.
const MARKER: &str = "/tmp/.k2-x11-dir-root-e2e";
const TARGET: &str = "/tmp/k2x-target";
const NOWHERE: &str = "/tmp/k2x-nowhere";
/// Every path a row may make, and so the only ones a row removes.
const MINE: [&str; 3] = [X11, TARGET, NOWHERE];
/// `nobody` on Debian/Ubuntu and Arch.
const OTHER: u32 = 65534;
const TMPFS_MAGIC: i64 = 0x0102_1994;

fn ns(p: &str) -> String {
    std::fs::read_link(p).unwrap_or_else(|e| panic!("{p}: {e}")).display().to_string()
}

/// The production context, after proving this is the script's namespace.
fn root_ctx() -> Ctx {
    // SAFETY: geteuid has no preconditions.
    assert_eq!(unsafe { libc::geteuid() }, 0, "the x11-dir root rows run as root (scripts/test/desktop-x11-dir-root.sh)");
    assert_eq!(std::env::var("K2_X11_ROOT_E2E").as_deref(), Ok("1"), "run by scripts/test/desktop-x11-dir-root.sh only");
    assert_ne!(ns("/proc/self/ns/mnt"), ns("/proc/1/ns/mnt"), "refusing: not in a private mount namespace (the box's own /tmp)");
    // SAFETY: statfs on a NUL-terminated path into a zeroed struct.
    let mut sf: libc::statfs = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::statfs(c"/tmp".as_ptr(), &mut sf) }, 0, "statfs /tmp");
    assert_eq!(sf.f_type as i64, TMPFS_MAGIC, "refusing: /tmp is not the namespace's own tmpfs");
    assert!(std::fs::symlink_metadata(MARKER).map(|m| m.is_file()).unwrap_or(false), "refusing: {MARKER} is missing (not the script's tmpfs)");
    reset();
    Ctx::production()
}

/// Remove only what a row may have made; `/tmp` back to root:root 1777.
fn reset() {
    for p in MINE {
        match std::fs::symlink_metadata(p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => panic!("{p}: {e}"),
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(p).unwrap_or_else(|e| panic!("remove {p}: {e}")),
            Ok(_) => std::fs::remove_file(p).unwrap_or_else(|e| panic!("remove {p}: {e}")),
        }
    }
    std::os::unix::fs::chown("/tmp", Some(0), Some(0)).expect("chown /tmp");
    std::fs::set_permissions("/tmp", std::fs::Permissions::from_mode(0o1777)).expect("chmod /tmp");
}

fn result(ctx: &Ctx) -> Value {
    x11_dir(ctx).unwrap_or_else(|f| panic!("x11-dir refused: {} (code {})", f.msg, f.code))["result"].clone()
}

fn refused(ctx: &Ctx, want: &str) -> String {
    match x11_dir(ctx) {
        Ok(v) => panic!("x11-dir should refuse ({want}) but said {v}"),
        Err(f) => {
            assert!(f.msg.contains(want), "{} should say {want}", f.msg);
            f.msg
        }
    }
}

/// (kind, uid, gid, mode, inode) without following a link.
fn look(p: &str) -> (std::fs::FileType, u32, u32, u32, u64) {
    let m = std::fs::symlink_metadata(p).unwrap_or_else(|e| panic!("{p}: {e}"));
    (m.file_type(), m.uid(), m.gid(), m.mode() & 0o7777, m.ino())
}

fn mkdir(p: &str, uid: u32, gid: u32, mode: u32) {
    std::fs::create_dir(p).unwrap_or_else(|e| panic!("mkdir {p}: {e}"));
    std::os::unix::fs::chown(p, Some(uid), Some(gid)).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// A bound UNIX socket at `p` (an X server's), closed at once: the file stays.
fn socket_at(p: &str) {
    drop(std::os::unix::net::UnixListener::bind(p).unwrap_or_else(|e| panic!("bind {p}: {e}")));
}

#[test]
#[ignore]
fn x11_dir_root_missing_is_made_root_root_1777_then_present() {
    let ctx = root_ctx();
    assert_eq!(result(&ctx), "created");
    let (k, uid, gid, mode, ino) = look(X11);
    assert!(k.is_dir(), "a real folder");
    assert_eq!((uid, gid, mode), (0, 0, 0o1777), "root:root 1777");
    assert_eq!(result(&ctx), "present");
    assert_eq!(look(X11).4, ino, "the second call made nothing new");
    reset();
}

#[test]
#[ignore]
fn x11_dir_root_a_077_umask_still_gives_1777() {
    let ctx = root_ctx();
    // SAFETY: umask has no preconditions; put back below.
    let old = unsafe { libc::umask(0o077) };
    let r = result(&ctx);
    unsafe { libc::umask(old) };
    assert_eq!(r, "created");
    assert_eq!(look(X11).3, 0o1777, "fchmod, not the umask, sets the mode");
    reset();
}

#[test]
#[ignore]
fn x11_dir_root_a_setgid_tmp_of_another_group_still_gives_root_root() {
    let ctx = root_ctx();
    // A setgid parent hands its group to a new folder; the helper's fchown
    // must give it back to root.
    std::os::unix::fs::chown("/tmp", Some(0), Some(OTHER)).unwrap();
    std::fs::set_permissions("/tmp", std::fs::Permissions::from_mode(0o3777)).unwrap();
    assert_eq!(result(&ctx), "created");
    let (_, uid, gid, mode, _) = look(X11);
    assert_eq!((uid, gid, mode), (0, 0, 0o1777), "root:root 1777 under a setgid /tmp of group {OTHER}");
    reset();
}

#[test]
#[ignore]
fn x11_dir_root_an_administrators_folder_with_a_live_socket_is_present_and_untouched() {
    let ctx = root_ctx();
    // As K2 Web made it by hand (install -d -m 1777), with an X server's socket in it.
    mkdir(X11, 0, 0, 0o1777);
    socket_at("/tmp/.X11-unix/X150");
    let before = look(X11);
    let sock = look("/tmp/.X11-unix/X150");
    assert_eq!(result(&ctx), "present");
    assert_eq!(look(X11), before, "folder untouched");
    assert_eq!(look("/tmp/.X11-unix/X150"), sock, "the socket untouched");
    reset();
}

#[test]
#[ignore]
fn x11_dir_root_links_are_refused_and_neither_link_nor_target_changes() {
    let ctx = root_ctx();
    // To another account's private folder.
    mkdir(TARGET, OTHER, OTHER, 0o700);
    symlink(TARGET, X11).unwrap();
    let (link, target) = (look(X11), look(TARGET));
    refused(&ctx, "symlink");
    assert_eq!(look(X11), link);
    assert_eq!(std::fs::read_link(X11).unwrap(), Path::new(TARGET));
    assert_eq!(look(TARGET), target, "the target keeps its owner and mode");
    // To a root 1777 folder: still a link, still refused.
    std::fs::set_permissions(TARGET, std::fs::Permissions::from_mode(0o1777)).unwrap();
    std::os::unix::fs::chown(TARGET, Some(0), Some(0)).unwrap();
    refused(&ctx, "symlink");
    // Dangling: nothing is made at its far end.
    std::fs::remove_file(X11).unwrap();
    symlink(NOWHERE, X11).unwrap();
    refused(&ctx, "symlink");
    assert!(std::fs::symlink_metadata(NOWHERE).is_err(), "nothing made through a dangling link");
    reset();
}

#[test]
#[ignore]
fn x11_dir_root_another_owner_another_mode_or_a_file_is_refused_and_left_alone() {
    let ctx = root_ctx();
    mkdir(X11, OTHER, OTHER, 0o1777);
    let before = look(X11);
    refused(&ctx, &format!("belongs to uid {OTHER}"));
    assert_eq!(look(X11), before);
    reset();
    for mode in [0o755, 0o777, 0o1755] {
        mkdir(X11, 0, 0, mode);
        let before = look(X11);
        refused(&ctx, "not 1777");
        assert_eq!(look(X11), before, "mode {mode:o} left alone");
        reset();
    }
    std::fs::write(X11, b"").unwrap();
    let before = look(X11);
    refused(&ctx, "not a folder");
    assert_eq!(look(X11), before);
    reset();
}

#[test]
#[ignore]
fn x11_dir_root_a_tmp_without_sticky_or_not_roots_is_refused_and_nothing_made() {
    let ctx = root_ctx();
    std::fs::set_permissions("/tmp", std::fs::Permissions::from_mode(0o777)).unwrap();
    refused(&ctx, "no sticky bit");
    assert!(std::fs::symlink_metadata(X11).is_err(), "nothing made");
    reset();
    std::os::unix::fs::chown("/tmp", Some(OTHER), Some(0)).unwrap();
    refused(&ctx, "not root-owned");
    assert!(std::fs::symlink_metadata(X11).is_err(), "nothing made");
    reset();
}

/// Leaves the folder for the script's Xvfb step (run alone, last).
#[test]
#[ignore]
fn x11_dir_root_make_for_xvfb() {
    let ctx = root_ctx();
    assert_eq!(result(&ctx), "created");
    assert_eq!(look(X11).1, 0);
}
