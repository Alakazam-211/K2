//! Make folders and write files at `<root>/<rel>` without following a link
//! anywhere in `rel`.
//!
//! `root` is a folder the caller already trusts (it and its ancestors may be
//! links, like `/tmp` on macOS or a home folder on another disk). `rel` is
//! plain names only: no `..`, `.`, root or drive part ([`check_rel`]).
//!
//! Unix walks `rel` from an open handle of the folder above each part:
//! `openat(O_DIRECTORY|O_NOFOLLOW)` for a folder, `mkdirat` for a missing
//! one, and `openat(O_NOFOLLOW)` for the file. A link at any part is
//! refused, never followed, even one that appears between two steps.
//! Windows has no `openat`: each part is looked at with `symlink_metadata`
//! (a symlink or junction is refused) and the file is opened with
//! `FILE_FLAG_OPEN_REPARSE_POINT`.
//!
//! A file is written only when it is a regular file with no other name (a
//! hard link is refused), so a write never lands in a file outside `root`.

use std::fs::File;
use std::io::{self, Write};
use std::path::{Component, Path};

/// `rel` is one or more plain names (no `..`, `.`, root or drive part, and
/// on Windows no `:` or `\` inside a name).
pub fn check_rel(rel: &Path) -> io::Result<()> {
    let mut any = false;
    for c in rel.components() {
        match c {
            Component::Normal(name) => {
                #[cfg(windows)]
                {
                    let s = name.to_string_lossy();
                    if s.contains(':') || s.contains('\\') {
                        return Err(invalid(rel, "a name holds ':' or '\\'"));
                    }
                }
                let _ = name;
                any = true;
            }
            _ => return Err(invalid(rel, "only plain names are allowed (no '..', '.', root or drive part)")),
        }
    }
    if !any {
        return Err(invalid(rel, "empty path"));
    }
    Ok(())
}

fn invalid(rel: &Path, why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, format!("{}: {why}", rel.display()))
}

fn linked(rel: &Path) -> io::Error {
    io::Error::other(format!(
        "{}: a part of this path is a link or not a folder; it is not followed",
        rel.display()
    ))
}

/// Make `<root>/<rel>` and its missing parents below `root`, refusing a
/// link at any part of `rel`.
pub fn create_dir_all(root: &Path, rel: &Path) -> io::Result<()> {
    check_rel(rel)?;
    imp::open_dirs(root, rel, rel.components().count(), true).map(|_| ())
}

/// Create or replace the file `<root>/<rel>` with `bytes` (its parents are
/// made as needed). `mode` (unix) sets the permission bits after the write.
pub fn write_file(root: &Path, rel: &Path, bytes: &[u8], mode: Option<u32>) -> io::Result<()> {
    check_rel(rel)?;
    let mut f = imp::open_file(root, rel, false)?.expect("open_file without create_new always yields a file");
    f.set_len(0)?;
    f.write_all(bytes)?;
    set_mode(&f, mode)?;
    Ok(())
}

/// Write `bytes` to `<root>/<rel>` only when nothing is there yet (a file,
/// folder or link). `Ok(false)` when something already is.
pub fn write_new_file(root: &Path, rel: &Path, bytes: &[u8]) -> io::Result<bool> {
    check_rel(rel)?;
    match imp::open_file(root, rel, true)? {
        Some(mut f) => {
            f.write_all(bytes)?;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Read the regular file `<root>/<rel>` the way the writes open it: the
/// folders walked from `root` and the file opened from the last one's
/// handle, never through a link (`O_NOFOLLOW|O_NONBLOCK`), then
/// [`check_opened`], then at most `max` bytes. `Ok(None)` when nothing is
/// there (no folder is made); an error when it is bigger, a link, not a
/// regular file or a file with a second name.
pub fn read_file(root: &Path, rel: &Path, max: u64) -> io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    check_rel(rel)?;
    let Some(f) = imp::open_read(root, rel)? else { return Ok(None) };
    check_opened(&f, rel)?;
    let mut out = Vec::new();
    (&f).take(max + 1).read_to_end(&mut out)?;
    if out.len() as u64 > max {
        return Err(io::Error::other(format!("{}: too big (over {max} bytes)", rel.display())));
    }
    Ok(Some(out))
}

/// Replace the file `<root>/<rel>` (or make it) with `bytes` atomically:
/// a reader sees the old bytes or the new, never a cut-off file. An
/// existing target must be a regular file with one name (not a link).
pub fn replace_file(root: &Path, rel: &Path, bytes: &[u8]) -> io::Result<()> {
    check_rel(rel)?;
    imp::replace_file(root, rel, bytes)
}

#[cfg(test)]
thread_local! {
    static FAIL_STAGED_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// Makes every staged write on this test thread fail after `n` bytes,
/// until it is dropped (also when the test panics).
#[cfg(test)]
pub(crate) struct FailStagedWrite;

#[cfg(test)]
impl FailStagedWrite {
    pub(crate) fn after(n: usize) -> FailStagedWrite {
        FAIL_STAGED_AFTER.with(|c| c.set(Some(n)));
        FailStagedWrite
    }
}

#[cfg(test)]
impl Drop for FailStagedWrite {
    fn drop(&mut self) {
        FAIL_STAGED_AFTER.with(|c| c.set(None));
    }
}

/// The write of a replace's new bytes: the one place a test can make it
/// fail part way ([`FailStagedWrite`]).
fn write_staged(f: &mut File, bytes: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if let Some(n) = FAIL_STAGED_AFTER.with(|c| c.get()) {
        f.write_all(&bytes[..n.min(bytes.len())])?;
        return Err(io::Error::other("a staged write failed part way (test)"));
    }
    f.write_all(bytes)
}

/// The replace for a platform with no `renameat` (Windows), by path below
/// a folder `open_dirs` checked; built in tests on every platform. The new
/// bytes go to a temp file beside the target (`create_new`, never through a
/// link), synced and closed, then renamed over the target (Windows:
/// `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`, which replaces a link
/// itself, never what it points to). An existing target must be a regular
/// file with one name, not a link. The temp is removed when anything fails,
/// so the old file stays whole.
#[cfg(any(windows, test))]
mod by_path {
    use std::ffi::OsStr;
    use std::fs::{Metadata, OpenOptions};
    use std::io;
    use std::path::Path;

    fn is_link(m: &Metadata) -> bool {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return true;
            }
        }
        m.file_type().is_symlink()
    }

    /// Opening that never goes through a link.
    fn no_follow() -> OpenOptions {
        let mut o = OpenOptions::new();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            o.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        }
        o
    }

    pub(super) fn replace(dir: &Path, name: &OsStr, rel: &Path, bytes: &[u8]) -> io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let target = dir.join(name);
        let perms = match std::fs::symlink_metadata(&target) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
            Ok(m) if is_link(&m) => return Err(super::linked(rel)),
            Ok(_) => {
                let old = no_follow().read(true).open(&target)?;
                if is_link(&old.metadata()?) {
                    return Err(super::linked(rel));
                }
                super::check_opened(&old, rel)?;
                Some(old.metadata()?.permissions())
            }
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{}.{}.{n}.tmp", name.to_string_lossy(), std::process::id()));
        let done = (|| {
            let mut t = no_follow().write(true).create_new(true).open(&tmp)?;
            super::write_staged(&mut t, bytes)?;
            if let Some(p) = perms {
                t.set_permissions(p)?;
            }
            t.sync_all()?;
            drop(t);
            std::fs::rename(&tmp, &target)
        })();
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    }
}

fn set_mode(f: &File, mode: Option<u32>) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(m) = mode {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(m))?;
    }
    #[cfg(not(unix))]
    let _ = (f, mode);
    Ok(())
}

/// An opened existing file must be a regular file with one name.
fn check_opened(f: &File, rel: &Path) -> io::Result<()> {
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(io::Error::other(format!("{}: not a regular file", rel.display())));
    }
    if crate::private_fs::link_count(f)? > 1 {
        return Err(io::Error::other(format!(
            "{}: the file has another name (a hard link); not used",
            rel.display()
        )));
    }
    Ok(())
}

#[cfg(unix)]
mod imp {
    use super::{check_opened, linked};
    use std::ffi::{CString, OsStr};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    fn cname(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a name holds NUL"))
    }

    fn open_dir_at(dir: &OwnedFd, name: &CString) -> io::Result<OwnedFd> {
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat just returned this fd to us.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    fn is_link_refusal(e: &io::Error) -> bool {
        matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR))
    }

    /// Open `root` (followed: the caller trusts it), then the first `n`
    /// parts of `rel` as folders, making missing ones when `make`.
    pub(super) fn open_dirs(root: &Path, rel: &Path, n: usize, make: bool) -> io::Result<OwnedFd> {
        let root_dir = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_CLOEXEC)
            .open(root)?;
        let mut cur: OwnedFd = root_dir.into();
        for part in rel.components().take(n) {
            let name = cname(part.as_os_str())?;
            cur = match open_dir_at(&cur, &name) {
                Ok(fd) => fd,
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) && !make => return Err(e),
                Err(e) if e.raw_os_error() == Some(libc::ENOENT) => {
                    // SAFETY: a live fd we own and a NUL-terminated name.
                    let r = unsafe { libc::mkdirat(cur.as_raw_fd(), name.as_ptr(), 0o777 as libc::mode_t) };
                    if r != 0 {
                        let e = io::Error::last_os_error();
                        if e.raw_os_error() != Some(libc::EEXIST) {
                            return Err(e);
                        }
                    }
                    open_dir_at(&cur, &name).map_err(|e| if is_link_refusal(&e) { linked(rel) } else { e })?
                }
                Err(e) if is_link_refusal(&e) => return Err(linked(rel)),
                Err(e) => return Err(e),
            };
        }
        Ok(cur)
    }

    /// A temp file beside the target (`O_EXCL`, a name no one else uses),
    /// then `renameat` over it in the same opened folder: no path is looked
    /// up again and no link followed. An existing target is opened
    /// `O_NOFOLLOW` first and must pass [`check_opened`]; its mode carries
    /// over. The temp is removed when anything fails.
    pub(super) fn replace_file(root: &Path, rel: &Path, bytes: &[u8]) -> io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = open_dirs(root, rel, rel.components().count() - 1, true)?;
        let last = rel.components().next_back().expect("check_rel: at least one part").as_os_str();
        let name = cname(last)?;
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        let mode = if fd < 0 {
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::ENOENT) => None,
                _ if is_link_refusal(&e) => return Err(linked(rel)),
                _ => return Err(e),
            }
        } else {
            // SAFETY: openat just returned this fd to us.
            let old = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
            check_opened(&old, rel)?;
            Some(old.metadata()?.permissions())
        };
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp_name = format!(".{}.{}.{n}.tmp", last.to_string_lossy(), std::process::id());
        let tmp = cname(OsStr::new(&tmp_name))?;
        let tflags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // Private while it is written; the old file's mode (or 0o644) is
        // set on the handle before the rename.
        // SAFETY: a live fd we own and a NUL-terminated name.
        let tfd = unsafe { libc::openat(dir.as_raw_fd(), tmp.as_ptr(), tflags, 0o600 as libc::c_uint) };
        if tfd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat just returned this fd to us.
        let mut t = File::from(unsafe { OwnedFd::from_raw_fd(tfd) });
        let done = (|| {
            super::write_staged(&mut t, bytes)?;
            {
                use std::os::unix::fs::PermissionsExt;
                t.set_permissions(mode.unwrap_or_else(|| std::fs::Permissions::from_mode(0o644)))?;
            }
            t.sync_all()?;
            // SAFETY: live fds we own and NUL-terminated names.
            if unsafe { libc::renameat(dir.as_raw_fd(), tmp.as_ptr(), dir.as_raw_fd(), name.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        })();
        if done.is_err() {
            // SAFETY: a live fd we own and a NUL-terminated name.
            unsafe { libc::unlinkat(dir.as_raw_fd(), tmp.as_ptr(), 0) };
        }
        done
    }

    /// Open the file at `<root>/<rel>` to read, never through a link and
    /// making no folder: `Ok(None)` when it (or a folder above it) isn't there.
    pub(super) fn open_read(root: &Path, rel: &Path) -> io::Result<Option<File>> {
        let dir = match open_dirs(root, rel, rel.components().count() - 1, false) {
            Ok(d) => d,
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => return Ok(None),
            Err(e) => return Err(e),
        };
        let name = cname(rel.components().next_back().expect("check_rel: at least one part").as_os_str())?;
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(libc::ENOENT) => Ok(None),
                _ if is_link_refusal(&e) => Err(linked(rel)),
                _ => Err(e),
            };
        }
        // SAFETY: openat just returned this fd to us.
        Ok(Some(File::from(unsafe { OwnedFd::from_raw_fd(fd) })))
    }

    /// Open the file at `<root>/<rel>` for writing, never through a link.
    /// `create_new`: `Ok(None)` when anything is already there.
    pub(super) fn open_file(root: &Path, rel: &Path, create_new: bool) -> io::Result<Option<File>> {
        let n = rel.components().count();
        let dir = open_dirs(root, rel, n - 1, true)?;
        let name = cname(rel.components().next_back().expect("check_rel: at least one part").as_os_str())?;
        let mut flags = libc::O_WRONLY | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        if create_new {
            flags |= libc::O_EXCL;
        }
        // SAFETY: a live fd we own and a NUL-terminated name.
        let fd = unsafe { libc::openat(dir.as_raw_fd(), name.as_ptr(), flags, 0o666 as libc::c_uint) };
        if fd < 0 {
            let e = io::Error::last_os_error();
            if create_new && e.raw_os_error() == Some(libc::EEXIST) {
                return Ok(None);
            }
            if is_link_refusal(&e) {
                return Err(linked(rel));
            }
            return Err(e);
        }
        // SAFETY: openat just returned this fd to us.
        let f = File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        check_opened(&f, rel)?;
        Ok(Some(f))
    }
}

#[cfg(windows)]
mod imp {
    use super::{check_opened, linked};
    use std::fs::File;
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT};

    fn is_link(m: &std::fs::Metadata) -> bool {
        m.file_type().is_symlink() || m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }

    pub(super) fn open_dirs(root: &Path, rel: &Path, n: usize, make: bool) -> io::Result<PathBuf> {
        if !std::fs::metadata(root)?.is_dir() {
            return Err(io::Error::other(format!("{}: not a folder", root.display())));
        }
        let mut cur = root.to_path_buf();
        for part in rel.components().take(n) {
            cur.push(part);
            match std::fs::symlink_metadata(&cur) {
                Ok(m) if is_link(&m) || !m.is_dir() => return Err(linked(rel)),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound && !make => return Err(e),
                Err(e) if e.kind() == io::ErrorKind::NotFound => match std::fs::create_dir(&cur) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                        let m = std::fs::symlink_metadata(&cur)?;
                        if is_link(&m) || !m.is_dir() {
                            return Err(linked(rel));
                        }
                    }
                    Err(e) => return Err(e),
                },
                Err(e) => return Err(e),
            }
        }
        Ok(cur)
    }

    /// No `renameat` on Windows: the staged replace by path
    /// ([`super::by_path`]) in the folder `open_dirs` checked.
    pub(super) fn replace_file(root: &Path, rel: &Path, bytes: &[u8]) -> io::Result<()> {
        let dir = open_dirs(root, rel, rel.components().count() - 1, true)?;
        let name = rel.components().next_back().expect("check_rel: at least one part").as_os_str();
        super::by_path::replace(&dir, name, rel, bytes)
    }

    /// Open the file at `<root>/<rel>` to read, never through a link and
    /// making no folder: `Ok(None)` when it (or a folder above it) isn't there.
    pub(super) fn open_read(root: &Path, rel: &Path) -> io::Result<Option<File>> {
        let dir = match open_dirs(root, rel, rel.components().count() - 1, false) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let path = dir.join(rel.components().next_back().expect("check_rel: at least one part"));
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(m) if is_link(&m) => return Err(linked(rel)),
            Ok(_) => {}
        }
        let f = std::fs::OpenOptions::new().read(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&path)?;
        if is_link(&f.metadata()?) {
            return Err(linked(rel));
        }
        Ok(Some(f))
    }

    pub(super) fn open_file(root: &Path, rel: &Path, create_new: bool) -> io::Result<Option<File>> {
        let n = rel.components().count();
        let dir = open_dirs(root, rel, n - 1, true)?;
        let path = dir.join(rel.components().next_back().expect("check_rel: at least one part"));
        match std::fs::symlink_metadata(&path) {
            Ok(_) if create_new => return Ok(None),
            Ok(m) if is_link(&m) => return Err(linked(rel)),
            _ => {}
        }
        let mut o = std::fs::OpenOptions::new();
        o.write(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        if create_new {
            o.create_new(true);
        } else {
            o.create(true);
        }
        let f = match o.open(&path) {
            Ok(f) => f,
            Err(e) if create_new && e.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            Err(e) => return Err(e),
        };
        let m = f.metadata()?;
        if is_link(&m) {
            return Err(linked(rel));
        }
        check_opened(&f, rel)?;
        Ok(Some(f))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(label: &str) -> std::path::PathBuf {
        let p = crate::test_env::unique_temp_path(label);
        fs::create_dir_all(&p).expect("mkdir temp");
        p
    }

    #[test]
    fn writes_nested_files_and_replaces_them() {
        let root = temp("confined-write");
        write_file(&root, Path::new("a/b/c.txt"), b"one", None).expect("first write");
        write_file(&root, Path::new("a/b/c.txt"), b"2", None).expect("replace");
        assert_eq!(fs::read(root.join("a/b/c.txt")).expect("read"), b"2");
        assert!(!write_new_file(&root, Path::new("a/b/c.txt"), b"x").expect("new over existing"));
        assert!(write_new_file(&root, Path::new("a/d.txt"), b"x").expect("new"));
        create_dir_all(&root, Path::new("e/f")).expect("mkdirs");
        assert!(root.join("e/f").is_dir());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_names_that_are_not_plain() {
        let root = temp("confined-names");
        for rel in ["", "../x", "a/../x", "/x", "./x"] {
            let e = write_file(&root, Path::new(rel), b"x", None).expect_err(rel);
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{rel}: {e}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn never_writes_through_a_link_or_a_second_name() {
        let root = temp("confined-links");
        let outside = temp("confined-links-outside");
        std::os::unix::fs::symlink(&outside, root.join("dir-link")).expect("dir link");
        let e = write_file(&root, Path::new("dir-link/x.txt"), b"x", None).expect_err("folder link");
        assert!(e.to_string().contains("not followed"), "{e}");
        let e = create_dir_all(&root, Path::new("dir-link/sub")).expect_err("folder link mkdir");
        assert!(e.to_string().contains("not followed"), "{e}");

        fs::write(outside.join("target.txt"), b"keep").expect("target");
        std::os::unix::fs::symlink(outside.join("target.txt"), root.join("file-link")).expect("file link");
        let e = write_file(&root, Path::new("file-link"), b"x", None).expect_err("file link");
        assert!(e.to_string().contains("not followed"), "{e}");
        assert!(!write_new_file(&root, Path::new("file-link"), b"x").expect("new over a link"));

        fs::hard_link(outside.join("target.txt"), root.join("second-name")).expect("hard link");
        let e = write_file(&root, Path::new("second-name"), b"x", None).expect_err("hard link");
        assert!(e.to_string().contains("another name"), "{e}");

        assert_eq!(fs::read(outside.join("target.txt")).expect("read"), b"keep");
        assert!(!outside.join("x.txt").exists() && !outside.join("sub").exists());
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    /// A replace whose write fails part way (a full disk) leaves the old
    /// file whole and no temp file, on the path Windows runs and on this
    /// platform's; a retry then writes the new bytes.
    #[test]
    fn a_replace_that_fails_part_way_leaves_the_old_file_whole_and_no_temp() {
        let root = temp("confined-stage-fail");
        fs::create_dir_all(root.join("w")).expect("mkdir");
        let old: &[u8] = b"# mine\n- my own line\n";
        let new: &[u8] = b"# mine\n- my own line\n- [[Backups]]\n";
        let rel = Path::new("w/_Index.md");
        let names = || -> Vec<String> {
            fs::read_dir(root.join("w")).expect("ls").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect()
        };
        for platform in [false, true] {
            fs::write(root.join(rel), old).expect("old");
            {
                let _fail = FailStagedWrite::after(4);
                let r = if platform {
                    replace_file(&root, rel, new)
                } else {
                    by_path::replace(&root.join("w"), std::ffi::OsStr::new("_Index.md"), rel, new)
                };
                assert!(r.is_err(), "platform {platform}: the write was made to fail");
            }
            assert_eq!(fs::read(root.join(rel)).expect("read"), old, "platform {platform}: the old file was cut");
            assert_eq!(names(), vec!["_Index.md".to_string()], "platform {platform}: a temp file was left");
            if platform {
                replace_file(&root, rel, new).expect("retry");
            } else {
                by_path::replace(&root.join("w"), std::ffi::OsStr::new("_Index.md"), rel, new).expect("retry");
            }
            assert_eq!(fs::read(root.join(rel)).expect("read"), new);
            assert_eq!(names(), vec!["_Index.md".to_string()]);
        }
        let _ = fs::remove_dir_all(&root);
    }

    /// The replace swaps in a whole new file (a new inode, so no reader
    /// sees the old one cut short) and leaves no temp file; it makes a
    /// missing file, and refuses a target that is a link or has a second
    /// name, changing nothing.
    #[cfg(unix)]
    #[test]
    fn replace_is_atomic_leaves_no_temp_and_refuses_links() {
        use std::os::unix::fs::MetadataExt;
        let root = temp("confined-replace");
        let rel = Path::new("w/_Index.md");
        replace_file(&root, rel, b"first").expect("make");
        let before = fs::metadata(root.join(rel)).expect("meta").ino();
        replace_file(&root, rel, b"second").expect("replace");
        assert_eq!(fs::read(root.join(rel)).expect("read"), b"second");
        assert_ne!(fs::metadata(root.join(rel)).expect("meta").ino(), before, "replaced in place, not swapped in");
        let names: Vec<String> = fs::read_dir(root.join("w")).expect("ls").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["_Index.md".to_string()], "a temp file was left");

        let outside = temp("confined-replace-outside");
        fs::write(outside.join("t.md"), b"keep").expect("target");
        std::os::unix::fs::symlink(outside.join("t.md"), root.join("w/link.md")).expect("link");
        let e = replace_file(&root, Path::new("w/link.md"), b"x").expect_err("a link");
        assert!(e.to_string().contains("not followed"), "{e}");
        assert!(fs::symlink_metadata(root.join("w/link.md")).expect("meta").file_type().is_symlink());
        fs::hard_link(outside.join("t.md"), root.join("w/second.md")).expect("hard link");
        let e = replace_file(&root, Path::new("w/second.md"), b"x").expect_err("a second name");
        assert!(e.to_string().contains("another name"), "{e}");
        assert_eq!(fs::read(outside.join("t.md")).expect("read"), b"keep");
        let names: Vec<String> = fs::read_dir(root.join("w")).expect("ls").map(|e| e.expect("entry").file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 3, "a temp file was left: {names:?}");
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }
}
