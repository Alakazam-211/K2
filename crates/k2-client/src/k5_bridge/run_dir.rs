//! The handover socket's folder and file (PRD 6.3, S5).
//!
//! Before binding, K2's daemon checks `<home>/.k2/run` with `lstat`: a real
//! folder (not a link), owned by this user, mode 0700; otherwise it binds
//! nothing. A stale socket at the name is removed, then bound; anything
//! else at the name is refused. The socket is made 0600.

use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

/// Make `dir` if it isn't there (mode 0700, never through a link), then
/// hold it to the rules.
pub fn check_run_dir(dir: &Path, uid: u32) -> Result<(), String> {
    if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(dir) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(format!("can't make {} ({e})", dir.display()));
        }
    }
    let meta = std::fs::symlink_metadata(dir).map_err(|e| format!("can't look at {} ({e})", dir.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("{} is a link, not a folder", dir.display()));
    }
    if !meta.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    if meta.uid() != uid {
        return Err(format!("{} belongs to uid {}, not {uid}", dir.display(), meta.uid()));
    }
    let mode = meta.permissions().mode() & 0o7777;
    if mode != 0o700 {
        return Err(format!("{} has mode {mode:o}, not 700", dir.display()));
    }
    Ok(())
}

/// Check the folder, clear a stale socket, bind, and make the socket 0600.
pub fn bind_socket(dir: &Path, name: &str, uid: u32) -> Result<(UnixListener, PathBuf), String> {
    check_run_dir(dir, uid)?;
    let path = dir.join(name);
    match std::fs::symlink_metadata(&path) {
        Ok(m) if m.file_type().is_socket() => {
            std::fs::remove_file(&path).map_err(|e| format!("can't remove the old socket ({e})"))?;
        }
        Ok(_) => return Err(format!("{} is something other than a socket", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("can't look at {} ({e})", path.display())),
    }
    let listener = UnixListener::bind(&path).map_err(|e| format!("can't listen on {} ({e})", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(|e| {
        let _ = std::fs::remove_file(&path);
        format!("can't make the socket private ({e})")
    })?;
    Ok((listener, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uid() -> u32 {
        unsafe { libc::getuid() }
    }

    fn tmp() -> PathBuf {
        // /tmp, not the temp dir: a socket path has a short limit (104
        // bytes on macOS, whose temp dir is long).
        let d = PathBuf::from("/tmp").join(format!("k5-run-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// T5b: a link or a wrong mode: no bind.
    #[test]
    fn t5b_only_a_private_real_folder() {
        let home = tmp();
        let run = home.join("run");
        // Made fresh: 0700, and a socket binds.
        let (_l, path) = bind_socket(&run, "k5-handover.sock", uid()).unwrap();
        let mode = std::fs::symlink_metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // A stale socket is replaced.
        drop(_l);
        assert!(bind_socket(&run, "k5-handover.sock", uid()).is_ok());
        // Wrong mode: refused.
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(bind_socket(&run, "x.sock", uid()).unwrap_err().contains("mode"));
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Another owner: refused.
        assert!(check_run_dir(&run, uid() + 1).unwrap_err().contains("belongs to"));
        // A link to a private folder: refused.
        let real = home.join("elsewhere");
        std::fs::DirBuilder::new().mode(0o700).create(&real).unwrap();
        let link = home.join("alias");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(bind_socket(&link, "x.sock", uid()).unwrap_err().contains("is a link, not a folder"));
        // A plain file at the socket's name: refused, left alone.
        std::fs::write(run.join("file.sock"), b"x").unwrap();
        assert!(bind_socket(&run, "file.sock", uid()).is_err());
        assert_eq!(std::fs::read(run.join("file.sock")).unwrap(), b"x");
    }
}
