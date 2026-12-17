//! The move and the move back, and free disk space: what each writes is
//! added up per filesystem and compared with what is free there before
//! anything is written. The daemon keeps running on the same disk, so a
//! move that filled it would stop the running daemon from saving: short of
//! space, the move refuses with both numbers and says what to free.
//!
//! What counts as free is what a normal user may still write (the daemon
//! runs as one): not the blocks a filesystem keeps for root. Sizes are
//! printed in MB of 1024 x 1024 bytes, as `df -m` prints them: a need
//! rounded up, what is free rounded down.

use super::{Ctx, BACKUP_BASE, MOVE_JSON};
use std::path::{Path, PathBuf};

pub(super) const MB: u64 = 1 << 20;
/// What stays free on the disk the daemon's home is on, after the move: the
/// daemon keeps writing there.
pub(super) const KEEP_HOME: u64 = 256 * MB;
/// What stays free on any other disk the move writes to.
pub(super) const KEEP_OTHER: u64 = 64 * MB;
/// The new daemon's first start, beside the databases it may write out once
/// more (migrations): logs, staged programs, small files.
pub(super) const FIRST_START: u64 = 64 * MB;
/// The small files of a backup (the unit, its drop-ins, `move.json`, the
/// tunnel certificate and key).
pub(super) const SMALL_FILES: u64 = MB;

/// One thing the move writes: where, how much, and what it is (a noun, for
/// the refusal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Need {
    pub(super) at: PathBuf,
    pub(super) bytes: u64,
    pub(super) what: String,
}

pub(super) fn need(at: &Path, bytes: u64, what: &str) -> Need {
    Need { at: at.to_path_buf(), bytes, what: what.to_string() }
}

/// A filesystem, as the check groups by it. Two paths are on one when they
/// have the same device, or exactly the same counts (subvolumes of one
/// disk have devices of their own and share its space).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Disk {
    pub(super) dev: u64,
    pub(super) blocks: u64,
    pub(super) blocks_free: u64,
    /// What a normal user may still write, in bytes.
    pub(super) free: u64,
}

impl Disk {
    fn same(&self, o: &Disk) -> bool {
        self.dev == o.dev || (self.blocks, self.blocks_free, self.free) == (o.blocks, o.blocks_free, o.free)
    }
}

/// The nearest folder at or above `p` that is there.
fn existing(p: &Path) -> &Path {
    let mut at = p;
    while std::fs::symlink_metadata(at).is_err() {
        match at.parent() {
            Some(up) => at = up,
            None => break,
        }
    }
    at
}

/// The filesystem `p` is (or will be) on.
#[allow(clippy::unnecessary_cast)] // statvfs's field types differ between systems
pub(super) fn disk_of(ctx: &Ctx, p: &Path) -> Result<Disk, String> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;
    let at = existing(p);
    let dev = std::fs::metadata(at).map_err(|e| format!("{}: {e}", at.display()))?.dev();
    let c = std::ffi::CString::new(at.as_os_str().as_bytes()).map_err(|_| format!("{}: a NUL in the path", at.display()))?;
    // SAFETY: an all-zero statvfs is a valid value to pass in to be filled.
    let mut v: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a NUL-terminated path and a statvfs of this function's own.
    if unsafe { libc::statvfs(c.as_ptr(), &mut v) } != 0 {
        return Err(format!("{}: {}", at.display(), std::io::Error::last_os_error()));
    }
    let free = (v.f_bavail as u64).saturating_mul(v.f_frsize as u64);
    Ok(Disk { dev, blocks: v.f_blocks as u64, blocks_free: v.f_bfree as u64, free: test_free(ctx).unwrap_or(free) })
}

/// The test stand-in's free bytes (debug builds only): the number in
/// `<root>/test-free-bytes`, for every disk.
#[cfg(debug_assertions)]
fn test_free(ctx: &Ctx) -> Option<u64> {
    if !ctx.test {
        return None;
    }
    std::fs::read_to_string(ctx.root.join("test-free-bytes")).ok().and_then(|t| t.trim().parse().ok())
}

#[cfg(not(debug_assertions))]
fn test_free(_: &Ctx) -> Option<u64> {
    None
}

/// Bytes as MB, rounded up (a need).
pub(super) fn mb_up(b: u64) -> u64 {
    b.div_ceil(MB)
}

/// One filesystem's part of the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Part {
    disk: Disk,
    needs: Vec<Need>,
    /// What must stay free on it.
    keep: u64,
}

impl Part {
    fn total(&self) -> u64 {
        self.needs.iter().fold(self.keep, |a, n| a.saturating_add(n.bytes))
    }

    /// The places on it, each once.
    fn places(&self) -> String {
        let mut v: Vec<String> = Vec::new();
        for n in &self.needs {
            let s = n.at.display().to_string();
            if !v.contains(&s) {
                v.push(s);
            }
        }
        match v.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => v.join(""),
        }
    }
}

/// The needs grouped by filesystem. `home`: the daemon's own folder
/// (`~/.k2`), whose disk keeps `keep_home` free.
pub(super) fn group(needs: &[Need], home: &Path, keep_home: u64, disk: &dyn Fn(&Path) -> Result<Disk, String>) -> Result<Vec<Part>, String> {
    let home_disk = disk(home)?;
    let mut parts: Vec<Part> = Vec::new();
    for n in needs.iter().filter(|n| n.bytes > 0) {
        let d = disk(&n.at)?;
        match parts.iter_mut().find(|p| p.disk.same(&d)) {
            Some(p) => p.needs.push(n.clone()),
            None => parts.push(Part { disk: d, needs: vec![n.clone()], keep: if d.same(&home_disk) { keep_home } else { KEEP_OTHER } }),
        }
    }
    Ok(parts)
}

/// The plan's lines, one per filesystem.
pub(super) fn ok_lines(parts: &[Part]) -> Vec<String> {
    parts.iter().map(|p| format!("{} MB needed, {} MB free on the disk with {}", mb_up(p.total()), p.disk.free / MB, p.places())).collect()
}

/// The refusal's lines about the filesystems that are short: both numbers,
/// how much to free, and what the space is for. `None`: every one has room.
pub(super) fn short_lines(parts: &[Part]) -> Option<Vec<String>> {
    let short: Vec<&Part> = parts.iter().filter(|p| p.disk.free < p.total()).collect();
    if short.is_empty() {
        return None;
    }
    let mut l = Vec::new();
    for p in short {
        let (want, have) = (mb_up(p.total()), p.disk.free / MB);
        l.push(format!("  The disk with {}: {want} MB needed, {have} MB free. Free at least {} MB on it.", p.places(), want - have.min(want)));
        let mut items: Vec<String> = p.needs.iter().map(|n| format!("{} MB {}", mb_up(n.bytes), n.what)).collect();
        items.push(format!("{} MB that must stay free for the running server", mb_up(p.keep)));
        l.push(format!("    What it is for: {}.", items.join("; ")));
    }
    Some(l)
}

/// A folder's size on disk by its files' lengths (no link followed).
pub(super) fn folder_bytes(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p).map(|d| d.flatten().map(|e| folder_bytes(&e.path())).sum()).unwrap_or(0)
}

/// What to free: the folders earlier moves left under the backup folder
/// (not `keep`, the one in use), and the usual places.
pub(super) fn what_to_free(ctx: &Ctx, keep: Option<&Path>, another_place: bool) -> Vec<String> {
    let mut l = Vec::new();
    let base = ctx.at(BACKUP_BASE);
    let mut old: Vec<PathBuf> = std::fs::read_dir(&base).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir() && Some(p.as_path()) != keep).collect()).unwrap_or_default();
    old.sort();
    for p in &old {
        let what = if p.join(MOVE_JSON).is_file() { "an earlier move's backup. Delete it only if you will never go back with it" } else { "an unfinished backup (no move.json). Delete it" };
        l.push(format!("  {} ({} MB): {what}: sudo rm -rf {}", p.display(), mb_up(folder_bytes(p)), p.display()));
    }
    l.push("  Old packages and logs: sudo apt-get clean; sudo journalctl --vacuum-size=100M. What is big: sudo du -xh / | sort -h | tail -n 30".to_string());
    if another_place {
        l.push("  Or put the backup on another disk: --backup-dir <a new folder there, under folders only root can write>".to_string());
    }
    l
}

/// Whether an error's words say a disk was full.
pub(super) fn says_full(text: &str) -> bool {
    ["No space left", "os error 28", "disk is full", "disk full"].iter().any(|w| text.contains(w))
}

/// Right before writing `bytes` at `p` during the backup: refused when it
/// would leave less than [`KEEP_OTHER`] free (the daemon is running, and
/// something else may have taken space since the check).
pub(super) fn room_for(ctx: &Ctx, p: &Path, bytes: u64) -> Result<(), String> {
    let d = disk_of(ctx, p)?;
    if d.free < bytes.saturating_add(KEEP_OTHER) {
        return Err(format!("{} MB are free on the disk with {}, too few for the next {} MB", d.free / MB, p.display(), mb_up(bytes)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(dev: u64, free_mb: u64) -> Disk {
        Disk { dev, blocks: 1000 + dev, blocks_free: free_mb, free: free_mb * MB }
    }

    /// One disk: everything adds up on it, with what stays free for the
    /// running server; the refusal gives both numbers and the difference.
    #[test]
    fn one_disk_short_of_space_says_both_numbers_and_what_to_free() {
        let needs = [
            need(Path::new("/var/backups/k2-to-k5"), 200 * MB + 1, "for the backup"),
            need(Path::new("/tmp"), 160 * MB, "for the new programs' copies"),
            need(Path::new("/home/k2/.local/bin"), 180 * MB, "for the new programs"),
            need(Path::new("/usr/local/bin"), 0, "nothing"),
        ];
        let at = |free: u64| group(&needs, Path::new("/home/k2"), KEEP_HOME, &move |_| Ok(disk(1, free))).expect("parts");
        // 201 + 160 + 180 + 256
        assert_eq!(short_lines(&at(798)), None);
        assert_eq!(ok_lines(&at(798)), ["797 MB needed, 798 MB free on the disk with /var/backups/k2-to-k5, /tmp and /home/k2/.local/bin"]);
        let l = short_lines(&at(330)).expect("short");
        assert_eq!(l[0], "  The disk with /var/backups/k2-to-k5, /tmp and /home/k2/.local/bin: 797 MB needed, 330 MB free. Free at least 467 MB on it.");
        assert_eq!(l[1], "    What it is for: 201 MB for the backup; 160 MB for the new programs' copies; 180 MB for the new programs; 256 MB that must stay free for the running server.");
        assert_eq!(l.len(), 2);
    }

    /// Several disks: each is checked alone, and only the short one named.
    /// Two devices with the very same counts are one disk's subvolumes.
    #[test]
    fn each_disk_is_checked_alone_and_subvolumes_together() {
        let needs = [need(Path::new("/var/b"), 100 * MB, "for the backup"), need(Path::new("/home/k2/x"), 100 * MB, "for the programs")];
        let two = |p: &Path| Ok(if p.starts_with("/home") { disk(2, 5000) } else { disk(1, 163) });
        let parts = group(&needs, Path::new("/home/k2"), KEEP_HOME, &two).expect("parts");
        let l = short_lines(&parts).expect("/var is short");
        assert_eq!(l[0], "  The disk with /var/b: 164 MB needed, 163 MB free. Free at least 1 MB on it.");
        assert_eq!(l.len(), 2, "{l:?}");
        let sub = |p: &Path| Ok(Disk { dev: if p.starts_with("/home") { 8 } else { 9 }, blocks: 7, blocks_free: 300, free: 300 * MB });
        let parts = group(&needs, Path::new("/home/k2"), KEEP_HOME, &sub).expect("parts");
        assert_eq!(parts.len(), 1, "subvolumes of one disk share its space: {parts:?}");
        assert!(short_lines(&parts).expect("short")[0].contains("456 MB needed, 300 MB free"));
    }

    /// A path that isn't there yet is on the disk of the nearest folder
    /// above it, and the free space read is a real one.
    #[test]
    fn a_new_folder_is_on_the_disk_of_the_folder_above_it() {
        let d = std::env::temp_dir();
        let ctx = Ctx { root: PathBuf::from("/"), test: false, me: 0, path: String::new() };
        let here = disk_of(&ctx, &d).expect("the temp folder's disk");
        let below = disk_of(&ctx, &d.join("not-there/at/all")).expect("a folder to come");
        assert_eq!(here.dev, below.dev);
        assert!(here.blocks > 0);
        assert!(room_for(&ctx, &d, u64::MAX / 2).expect_err("no disk has that").contains("too few for the next"));
    }

    #[test]
    fn a_full_disk_is_known_by_its_words() {
        for t in ["save k2-daemon: No space left on device (os error 28)", "Error: database or disk is full", "cat: write error: No space left on device"] {
            assert!(says_full(t), "{t}");
        }
        assert!(!says_full("sqlite3: database is locked"));
    }
}
