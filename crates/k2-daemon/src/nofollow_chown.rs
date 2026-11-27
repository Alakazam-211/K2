//! Change the owner of a folder tree without following a link.
//!
//! Used on resume or fork, over trees a previous cell's uid wrote. The walk
//! works from a held handle of the folder above each entry: a folder is
//! opened with `openat(O_DIRECTORY|O_NOFOLLOW)`, its own owner is changed on
//! that handle, and every other entry is changed with
//! `fchownat(AT_SYMLINK_NOFOLLOW)`. So a link in the tree has its own owner
//! changed and its target is never touched, and a folder swapped for a link
//! during the walk is not entered.
//!
//! The parent of `root` is opened normally: the caller builds it and trusts
//! it. `root` itself must not be a link.

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// Give the tree at `root` to `uid:gid`. Two passes, as a tree left by a
/// previous cell may be 0700 and owned by another uid: first every entry is
/// given to this process, top-down and best effort, so its folders can be
/// read; then every entry is given to `uid:gid`, bottom-up. Fails when
/// `root` is a link or missing, or when an entry can't be changed.
pub fn chown_tree_to(root: &Path, uid: u32, gid: u32) -> io::Result<()> {
    let (parent, name) = split(root)?;
    let st = lstat_at(&parent, &name)?;
    if st.st_mode & libc::S_IFMT == libc::S_IFLNK {
        return Err(io::Error::other(format!("{}: is a link; not followed", root.display())));
    }
    // SAFETY: geteuid/getegid have no preconditions.
    let (me_uid, me_gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    reclaim_at(&parent, &name, me_uid, me_gid);
    assign_at(&parent, &name, uid, gid)
}

/// Give the tree at `root` to this process, top-down, best effort (an entry
/// that can't be changed or read is skipped). A link at `root` is skipped.
pub fn reclaim_tree(root: &Path) {
    let Ok((parent, name)) = split(root) else { return };
    // SAFETY: geteuid/getegid have no preconditions.
    let (me_uid, me_gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    reclaim_at(&parent, &name, me_uid, me_gid);
}

/// Change the owner of `path` itself; a link has its own owner changed and
/// is not followed.
pub fn chown_entry(path: &Path, uid: u32, gid: u32) -> io::Result<()> {
    let (parent, name) = split(path)?;
    chown_at(&parent, &name, uid, gid)
}

/// The held parent folder of `path` and its last part.
fn split(path: &Path) -> io::Result<(OwnedFd, CString)> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("{}: no last part", path.display())))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
        .open(parent)?;
    Ok((dir.into(), cname(name)?))
}

fn cname(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name holds NUL"))
}

fn lstat_at(dir: &OwnedFd, name: &CStr) -> io::Result<libc::stat> {
    // SAFETY: a zeroed stat is a valid out-buffer; `dir` is live and `name`
    // NUL-terminated.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatat(dir.as_raw_fd(), name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(st)
}

fn chown_at(dir: &OwnedFd, name: &CStr, uid: u32, gid: u32) -> io::Result<()> {
    // SAFETY: `dir` is live and `name` NUL-terminated.
    let rc = unsafe {
        libc::fchownat(dir.as_raw_fd(), name.as_ptr(), uid as libc::uid_t, gid as libc::gid_t, libc::AT_SYMLINK_NOFOLLOW)
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Open `name` in `dir` as a folder, never through a link.
fn open_dir_at(dir: &OwnedFd, name: &CStr) -> io::Result<OwnedFd> {
    // SAFETY: `dir` is live and `name` NUL-terminated.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openat just returned this fd to us.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// A link or a non-folder (the open was refused, not followed).
fn not_a_folder(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR))
}

fn clear_errno() {
    // SAFETY: the errno location is this thread's own.
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = 0;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        *libc::__error() = 0;
    }
}

/// The names in a held folder, without `.` and `..`.
fn entries(dir: &OwnedFd) -> io::Result<Vec<CString>> {
    // SAFETY: dup of a live fd; the copy is handed to fdopendir, which owns
    // it until closedir.
    let copy = unsafe { libc::dup(dir.as_raw_fd()) };
    if copy < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `copy` is an fd we own.
    let d = unsafe { libc::fdopendir(copy) };
    if d.is_null() {
        let e = io::Error::last_os_error();
        // SAFETY: fdopendir failed, so `copy` is still ours to close.
        unsafe { libc::close(copy) };
        return Err(e);
    }
    let mut names = Vec::new();
    let result = loop {
        clear_errno();
        // SAFETY: `d` is a live DIR* only this function uses.
        let ent = unsafe { libc::readdir(d) };
        if ent.is_null() {
            let e = io::Error::last_os_error();
            break if e.raw_os_error().unwrap_or(0) == 0 { Ok(()) } else { Err(e) };
        }
        // SAFETY: readdir returned a live entry whose d_name is NUL-terminated.
        let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            names.push(name.to_owned());
        }
    };
    // SAFETY: `d` came from fdopendir and is closed once.
    unsafe { libc::closedir(d) };
    result.map(|()| names)
}

/// Pass 1: top-down. Change the entry first (changing an owner needs no read
/// access), then enter it only if it opens as a folder without following.
fn reclaim_at(dir: &OwnedFd, name: &CStr, uid: u32, gid: u32) {
    let _ = chown_at(dir, name, uid, gid);
    let Ok(sub) = open_dir_at(dir, name) else { return };
    let Ok(names) = entries(&sub) else { return };
    for n in names {
        reclaim_at(&sub, &n, uid, gid);
    }
}

/// Pass 2: bottom-up. A folder is changed on its own held handle after its
/// entries; anything else (a link included) is changed without following.
fn assign_at(dir: &OwnedFd, name: &CStr, uid: u32, gid: u32) -> io::Result<()> {
    match open_dir_at(dir, name) {
        Ok(sub) => {
            for n in entries(&sub)? {
                assign_at(&sub, &n, uid, gid)?;
            }
            // SAFETY: `sub` is a live fd we hold.
            if unsafe { libc::fchown(sub.as_raw_fd(), uid as libc::uid_t, gid as libc::gid_t) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }
        Err(e) if not_a_folder(&e) => chown_at(dir, name, uid, gid),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn base(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("nofollow-chown-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&p).expect("make test folder");
        p
    }

    /// The inode's change time in nanoseconds. A chown updates it even when
    /// the owner stays the same, so it shows which inodes a walk changed when
    /// the test (not root) gives a tree to its own uid.
    fn ctime(p: &Path) -> i128 {
        let m = std::fs::symlink_metadata(p).unwrap_or_else(|e| panic!("stat {}: {e}", p.display()));
        m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128
    }

    fn me() -> (u32, u32) {
        // SAFETY: no preconditions.
        unsafe { (libc::geteuid(), libc::getegid()) }
    }

    fn tick() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    /// A link inside the tree pointing at an outside file and an outside
    /// folder: both keep their change time and mode; the in-tree file and the
    /// links themselves are changed.
    #[test]
    fn chown_tree_changes_a_link_not_its_target() {
        let b = base("link");
        let outside = b.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret"), b"x").unwrap();
        let tree = b.join("tree");
        std::fs::create_dir_all(tree.join("sub")).unwrap();
        std::fs::write(tree.join("sub/own"), b"y").unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), tree.join("sub/to-file")).unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("to-dir")).unwrap();

        let before_file = ctime(&outside.join("secret"));
        let before_dir = ctime(&outside);
        let mode_file = std::fs::metadata(outside.join("secret")).unwrap().mode();
        let before_own = ctime(&tree.join("sub/own"));
        let before_link = ctime(&tree.join("sub/to-file"));
        tick();
        let (uid, gid) = me();
        chown_tree_to(&tree, uid, gid).expect("walk the tree");

        assert_eq!(ctime(&outside.join("secret")), before_file, "the link's target file was changed");
        assert_eq!(ctime(&outside), before_dir, "the link's target folder was changed");
        assert_eq!(std::fs::metadata(outside.join("secret")).unwrap().mode(), mode_file);
        assert!(ctime(&tree.join("sub/own")) > before_own, "an in-tree file was not changed (the marker does not work)");
        assert!(ctime(&tree.join("sub/to-file")) > before_link, "the link itself was not changed");

        // The reclaim pass alone (fork) leaves the targets alone too.
        tick();
        reclaim_tree(&tree);
        assert_eq!(ctime(&outside.join("secret")), before_file, "reclaim changed the link's target file");
        assert_eq!(ctime(&outside), before_dir, "reclaim changed the link's target folder");
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn chown_tree_refuses_a_link_at_the_root() {
        let b = base("root");
        let outside = b.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, b.join("tree")).unwrap();
        let before = ctime(&outside);
        tick();
        let (uid, gid) = me();
        let e = chown_tree_to(&b.join("tree"), uid, gid).expect_err("a link at the root must be refused");
        assert!(e.to_string().contains("is a link; not followed"), "{e}");
        assert_eq!(ctime(&outside), before, "the root link's target was changed");
        let _ = std::fs::remove_dir_all(&b);
    }

    /// A racer swaps a folder in the tree for a link to an outside tree, over
    /// and over, while the walk runs. The outside tree is never changed.
    #[test]
    fn chown_tree_racer_swapping_a_folder_for_a_link_never_reaches_outside() {
        let b = base("race");
        let outside = b.join("outside");
        std::fs::create_dir_all(outside.join("deep")).unwrap();
        std::fs::write(outside.join("deep/secret"), b"x").unwrap();
        let tree = b.join("tree");
        std::fs::create_dir_all(tree.join("d/inner")).unwrap();
        std::fs::write(tree.join("d/inner/f"), b"y").unwrap();
        std::os::unix::fs::symlink(&outside, tree.join("lnk")).unwrap();
        let watched = [outside.clone(), outside.join("deep"), outside.join("deep/secret")];
        let before: Vec<i128> = watched.iter().map(|p| ctime(p)).collect();
        tick();

        let stop = Arc::new(AtomicBool::new(false));
        let racer = {
            let stop = stop.clone();
            let tree = tree.clone();
            std::thread::spawn(move || {
                let (d, away, lnk) = (tree.join("d"), tree.join("d-away"), tree.join("lnk"));
                while !stop.load(Ordering::Relaxed) {
                    // d: folder -> link to outside -> folder again.
                    std::fs::rename(&d, &away).expect("move the folder away");
                    std::fs::rename(&lnk, &d).expect("put the link in its place");
                    std::fs::rename(&d, &lnk).expect("take the link back");
                    std::fs::rename(&away, &d).expect("put the folder back");
                }
            })
        };
        let (uid, gid) = me();
        for _ in 0..400 {
            // A walk that meets a moving entry may stop with an error; what
            // this test checks is the outside tree below.
            let _ = chown_tree_to(&tree, uid, gid);
            reclaim_tree(&tree);
        }
        stop.store(true, Ordering::Relaxed);
        racer.join().expect("racer thread");

        for (p, t) in watched.iter().zip(before) {
            assert_eq!(ctime(p), t, "{} outside the tree was changed during the race", p.display());
        }
        let _ = std::fs::remove_dir_all(&b);
    }

    /// The cell layer code changes owners only through this module.
    #[test]
    fn cell_layer_code_has_no_path_chown() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for f in ["v2_spawn.rs", "v1_sandboxes/policy.rs"] {
            let text = std::fs::read_to_string(src.join(f)).unwrap_or_else(|e| panic!("read {f}: {e}"));
            assert!(!text.contains("libc::chown("), "{f} calls libc::chown, which follows a link");
        }
    }

    #[test]
    fn chown_entry_changes_a_link_not_its_target() {
        let b = base("entry");
        std::fs::write(b.join("target"), b"x").unwrap();
        std::os::unix::fs::symlink(b.join("target"), b.join("lnk")).unwrap();
        let before = ctime(&b.join("target"));
        tick();
        let (uid, gid) = me();
        chown_entry(&b.join("lnk"), uid, gid).expect("change the link itself");
        assert_eq!(ctime(&b.join("target")), before, "the link's target was changed");
        let _ = std::fs::remove_dir_all(&b);
    }
}
