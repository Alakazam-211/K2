//! Open an absolute folder path one part at a time from `/`, never through a
//! link, and keep the folder open so a bind mount can use it.
//!
//! Each part is opened with `openat(O_PATH|O_DIRECTORY|O_NOFOLLOW)` from the
//! folder above it, and must be a folder. A link at any part is refused, as
//! is a relative path or a `..` part. The mount source is then
//! `/proc/self/fd/<n>` of the held folder, so a part renamed or replaced
//! after the walk does not change what gets mounted.
//!
//! The `k2-vmm-worker` binary includes this file with `#[path]`; the daemon
//! library builds it too, and its tests run there (the worker binary links
//! libkrun). Only std and libc are used.

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

/// A folder opened without following a link at any part of its path.
pub struct HeldDir {
    fd: OwnedFd,
}

impl HeldDir {
    /// Open `path` (absolute) from `/`, refusing a link at any part.
    pub fn open(path: &Path) -> io::Result<HeldDir> {
        Self::open_checked(path, &|_| Ok(()))
    }

    /// [`HeldDir::open`], and `check` sees each part's `stat` (`/` first,
    /// the folder itself last) and may refuse it with a reason.
    pub fn open_checked(path: &Path, check: &dyn Fn(&libc::stat) -> Result<(), String>) -> io::Result<HeldDir> {
        if !path.is_absolute() {
            return Err(refused(path, "not an absolute path"));
        }
        let mut cur = open_part(libc::AT_FDCWD, &cstr(path, b"/")?, path, check)?;
        for part in path.components() {
            match part {
                Component::RootDir | Component::CurDir => {}
                Component::Normal(name) => {
                    cur = open_part(cur.as_raw_fd(), &cstr(path, name.as_bytes())?, path, check)?;
                }
                Component::ParentDir | Component::Prefix(_) => {
                    return Err(refused(path, "a '..' part is not allowed"));
                }
            }
        }
        Ok(HeldDir { fd: cur })
    }

    /// The path a mount call takes as its source: the held folder itself.
    pub fn mount_source(&self) -> String {
        format!("/proc/self/fd/{}", self.fd.as_raw_fd())
    }

    /// The held folder's fd, for an `*at` call below it.
    pub fn raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

fn cstr(path: &Path, bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| refused(path, "a part holds NUL"))
}

fn refused(path: &Path, why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{}: {why}", path.display()))
}

/// Open one part as a folder from `dir`, not following a link.
fn open_part(
    dir: RawFd,
    name: &CString,
    path: &Path,
    check: &dyn Fn(&libc::stat) -> Result<(), String>,
) -> io::Result<OwnedFd> {
    // SAFETY: `dir` is AT_FDCWD or a live fd we hold; `name` is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            dir,
            name.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let e = io::Error::last_os_error();
        return Err(match e.raw_os_error() {
            Some(libc::ELOOP) | Some(libc::ENOTDIR) => {
                refused(path, "a part of this path is a link or not a folder; it is not followed")
            }
            _ => io::Error::new(e.kind(), format!("{}: {e}", path.display())),
        });
    }
    // SAFETY: openat just returned this fd to us.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: a zeroed stat is a valid out-buffer; `fd` is live.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
        return Err(refused(path, "a part of this path is a link or not a folder; it is not followed"));
    }
    check(&st).map_err(|why| refused(path, &why))?;
    Ok(fd)
}

#[cfg(test)]
mod tests {
    use super::HeldDir;
    use std::os::fd::AsRawFd;
    use std::path::{Path, PathBuf};

    /// A fresh folder under the temp dir, with every link in its path resolved
    /// (the walk refuses links, so the test base must have none).
    fn base(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after 1970")
            .as_nanos();
        let p = std::env::temp_dir().join(format!("held-dir-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).expect("make test folder");
        std::fs::canonicalize(&p).expect("resolve test folder")
    }

    fn assert_refused(path: &Path) {
        match HeldDir::open(path) {
            Ok(h) => panic!(
                "{} was opened (as {}); a link part must be refused",
                path.display(),
                std::fs::read_link(h.mount_source()).expect("read held fd").display()
            ),
            Err(e) => {
                assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "{e}");
                assert!(e.to_string().contains("is a link or not a folder"), "{e}");
            }
        }
    }

    #[test]
    fn held_dir_mount_source_is_the_held_fd_of_the_real_folder() {
        let b = base("real");
        let ws = b.join("ws");
        std::fs::create_dir(&ws).unwrap();
        let held = HeldDir::open(&ws).expect("a real folder opens");
        assert_eq!(held.mount_source(), format!("/proc/self/fd/{}", held.fd.as_raw_fd()));
        assert_eq!(std::fs::read_link(held.mount_source()).unwrap(), ws);
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn held_dir_refuses_a_link_at_the_last_part() {
        let b = base("last");
        let outside = b.join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, b.join("ws")).unwrap();
        assert_refused(&b.join("ws"));
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn held_dir_refuses_a_link_at_a_middle_part() {
        let b = base("middle");
        std::fs::create_dir_all(b.join("outside/ws")).unwrap();
        std::os::unix::fs::symlink(b.join("outside"), b.join("home")).unwrap();
        assert_refused(&b.join("home/ws"));
        let _ = std::fs::remove_dir_all(&b);
    }

    #[test]
    fn held_dir_refuses_relative_paths_parent_parts_and_files() {
        let b = base("shape");
        std::fs::create_dir(b.join("ws")).unwrap();
        std::fs::write(b.join("file"), b"x").unwrap();
        for p in [PathBuf::from("ws"), b.join("ws/../ws")] {
            let e = HeldDir::open(&p).err().unwrap_or_else(|| panic!("{} was opened", p.display()));
            assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput, "{e}");
        }
        assert_refused(&b.join("file"));
        let _ = std::fs::remove_dir_all(&b);
    }

    /// A part swapped for a link after the walk: the mount source still names
    /// the folder that was opened, never the link's target.
    #[test]
    fn held_dir_keeps_the_opened_folder_when_a_part_is_swapped_for_a_link() {
        let b = base("swap");
        let ws = b.join("ws");
        let outside = b.join("outside");
        std::fs::create_dir(&ws).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let held = HeldDir::open(&ws).expect("a real folder opens");
        std::fs::rename(&ws, b.join("moved")).unwrap();
        std::os::unix::fs::symlink(&outside, &ws).unwrap();
        assert_eq!(std::fs::read_link(held.mount_source()).unwrap(), b.join("moved"));
        let _ = std::fs::remove_dir_all(&b);
    }

    /// The worker's bind sites mount from a held folder or socket, not from a
    /// path (through `vmm_launch`, which opens them with `HeldDir`).
    #[test]
    fn vmm_worker_binds_mount_held_folders() {
        let src = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("src/bin/k2-vmm-worker.rs"),
        )
        .expect("read the worker source");
        assert!(src.contains("#[path = \"../held_dir.rs\"]"), "the worker must include held_dir.rs");
        assert!(src.contains("crate::vmm_launch::open_source(ws, "), "the workspace bind must open its source held");
        assert!(src.contains("crate::vmm_launch::open_source(src, owners)"), "the mirror binds must open their source held");
        assert!(src.contains("crate::vmm_launch::open_socket(sock, "), "the cell socket bind must open its source held");
        assert_eq!(
            src.matches("Some(held.mount_source().as_str())").count(),
            3,
            "the workspace, mirror and cell socket binds take the held fd as their source"
        );
        let launch = include_str!("vmm_launch.rs");
        assert!(launch.contains("HeldDir::open_checked(path, "), "vmm_launch opens sources with HeldDir");
        for old in ["canonicalize(&ws)", "canonicalize(&src)", "Some(ws.as_path())", "Some(src.as_path())", "Some(sock.as_path())"] {
            assert!(!src.contains(old), "the worker still binds from a path: {old}");
        }
    }
}
