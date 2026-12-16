//! The move's backup keeps the server's tunnel certificate and key
//! (`~/.k2/tunnel-cert.pem`, `~/.k2/tunnel-key.pem`) as they were before
//! the move, in `<backup>/tunnel/` (root only): the name a K2 server has
//! is under K2's zone, and if anything replaced that certificate after the
//! move, the move back's owner still has it. The daemon user copies them
//! (root reads nothing under the home), into a folder handed to that user
//! for the copy and then back to root, as the database copies are.

use super::{as_user, Ctx, Step, User};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

/// The files kept, by name, in `~/.k2`.
pub(super) const FILES: [&str; 2] = ["tunnel-cert.pem", "tunnel-key.pem"];
/// The folder in the backup.
pub(super) const DIR: &str = "tunnel";

/// Copies each file that is there (a regular file, by its name) into
/// `<backup>/tunnel/`: the names copied. None there: nothing made.
pub(super) fn save(ctx: &Ctx, user: &User, k2_home: &Path, backup: &Path) -> Step<Vec<String>> {
    let here: Vec<&str> = FILES.iter().copied().filter(|f| std::fs::symlink_metadata(k2_home.join(f)).is_ok_and(|m| m.is_file())).collect();
    if here.is_empty() {
        return Ok(Vec::new());
    }
    let dir = backup.join(DIR);
    let fail = |what: String| vec![format!("{what}. Nothing on the server was changed.")];
    std::fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|e| fail(format!("make {}: {e}", dir.display())))?;
    std::os::unix::fs::chown(&dir, Some(user.uid), Some(user.gid)).map_err(|e| fail(format!("chown {}: {e}", dir.display())))?;
    let mut done = Vec::new();
    for f in here {
        let (src, dst): (PathBuf, PathBuf) = (k2_home.join(f), dir.join(f));
        let (s, d) = (src.to_string_lossy().into_owned(), dst.to_string_lossy().into_owned());
        let r = as_user(ctx, user, "cp", &["-n", "--", s.as_str(), d.as_str()]);
        if !r.ok {
            return Err(fail(format!("copy {s} as {}: {}", user.name, r.why())));
        }
        done.push(f.to_string());
    }
    // SAFETY: getegid has no preconditions.
    let my_gid = unsafe { libc::getegid() };
    std::os::unix::fs::chown(&dir, Some(ctx.me), Some(my_gid)).map_err(|e| fail(format!("chown {} back to root: {e}", dir.display())))?;
    // Each copy root's, 0600, through the file itself (never following a
    // name the daemon user could have made a link while it wrote there).
    for f in &done {
        let p = dir.join(f);
        own(&p, ctx.me, my_gid).map_err(|e| fail(format!("hand {} to root: {e}", p.display())))?;
    }
    Ok(done)
}

/// Opens `p` without following a link at its name (nor blocking on a
/// FIFO), checks it is a plain file, and makes it `uid:gid` 0600.
fn own(p: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY).open(p)?;
    if !f.metadata()?.is_file() {
        return Err(std::io::Error::other("not a plain file"));
    }
    std::os::unix::fs::fchown(&f, Some(uid), Some(gid))?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))
}
