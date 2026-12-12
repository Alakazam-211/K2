//! A pool VM's files, root side (pool PRD §7.2, T4/T11; the Steward's
//! no-follow condition; step 8d): [`prepare`] fills the jail from a
//! [`VmPlan`] and [`teardown`] empties it at Release.
//!
//! Every path is walked one component at a time from `/` with
//! `O_NOFOLLOW` (`openat`), and every change is made relative to the
//! folder fd it is in (`mkdirat`, `linkat`, `unlinkat`, `fchown` and
//! `fchmod` on fds). So a link planted anywhere, by the VMM in its jail or
//! by anyone in a folder above, is refused and never followed. Below
//! `data_dir` every folder root walks through must be root's and not
//! group or other writable (`vm_disk_bad`).
//!
//! **The quota first** (step 8e3, [`super::vmquota`]): before any file of
//! the VM exists, the VM's project (its gid) and the VMM's uid must hold
//! nothing (`vm_quota_busy` otherwise), and both limits are set: the
//! project to the disks' apparent sizes plus headroom, the VMM's uid to
//! [`VMM_USER_QUOTA`]. `root/` is put in the project with `PROJINHERIT`,
//! and every file root makes there is put in it too. The VMM owns none of
//! its disks, since a file's owner can take it out of its project.
//!
//! The jail, `<data_dir>/jail/firecracker/<key>/root` (the jailer's
//! layout): `firecracker/<key>` is made fresh (`vm_key_in_use` if it
//! exists), root 0700; `root/` belongs to the VMM (`vmm:gid` 0750; the
//! jailer makes it the VMM's 0700 in any case) so it can make its vsock
//! socket there. In it:
//! - every file is a **reflink** (`FICLONE`; a plain copy where the
//!   filesystem has none, reported in [`Prepared::copied`]), made
//!   `O_EXCL` from a source opened no-follow. Image files are checked
//!   against the identities root hashed ([`VerifiedImage::file_ids`])
//!   first. Never a hard link to an image: a link moves the image's ctime
//!   (its identity) and would hand the VMM the image's own inode.
//! - `vmlinux` and the read-only drives (the toolchain): `root:gid` 0440,
//!   so the VMM reads them and can't change them.
//! - rootfs, scratch, a throwaway cache copy: `root:gid` 0660 (the VMM
//!   writes them through its group).
//! - the account's cache (a `keep` drive): the cache file itself, put in
//!   the VM's project (a hard link across projects is `EXDEV`), hard
//!   linked in and made `root:gid` 0660 for the VM's life. Made from
//!   `templates/cache.ext4` on first use. The caller records it in the
//!   lease ([`kept_paths`], `vmlease::set_kept`) and writes the lease
//!   **before** `prepare`, so a crash can never leave it with the VM's
//!   ids unrecorded.
//! - `vm.json`, root:gid 0440.
//!
//! [`teardown`] (Release, and after a failed `prepare`), in the Steward's
//! order: deletes the jail tree depth-first through fds, never following a
//! link, at most [`TREE_DEPTH_MAX`] deep and [`TREE_ENTRIES_MAX`] entries;
//! then each kept file goes back to project 0, is cut back to its
//! attach-time size if it grew, and is given back to root (`fchown 0:0`,
//! `fchmod 0600`, which also drops any set-id bit); then, only if all of
//! that worked, both limits are cleared. A missing jail is not an error, so
//! it can run again (a crash part way is finished at root start).

use std::ffi::{CStr, CString};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use k2_node_proto::admin::AdminRefusal;

use super::vm::{DiskPlan, FileId, VerifiedImage, VmPlan, VmUids};
use super::vmquota::{QuotaKind, VmQuota, PROJECT_HEADROOM, VMM_USER_QUOTA};

pub const VM_DISK_BAD: &str = "vm_disk_bad";
/// The VM's project or the VMM's uid already holds blocks.
pub const VM_QUOTA_BUSY: &str = "vm_quota_busy";
pub const VM_DISK_MISSING: &str = "vm_disk_missing";
pub const VM_KEY_IN_USE: &str = super::vmlease::VM_KEY_IN_USE;
/// The empty cache an account's first job with that cache starts from.
pub const CACHE_TEMPLATE: &str = "cache.ext4";
/// Teardown's limits on what a VMM may have left in its jail.
pub const TREE_DEPTH_MAX: usize = 16;
pub const TREE_ENTRIES_MAX: usize = 4096;

fn bad(m: impl Into<String>) -> AdminRefusal {
    AdminRefusal::new(VM_DISK_BAD, m)
}

fn cstr(name: &str) -> Result<CString, AdminRefusal> {
    if name.is_empty() || name.contains('/') || name == "." || name == ".." {
        return Err(bad(format!("{name:?}: not one plain name")));
    }
    CString::new(name).map_err(|_| bad("a NUL in a name"))
}

fn err(what: &str, name: &str) -> AdminRefusal {
    let e = std::io::Error::last_os_error();
    let code = if e.kind() == std::io::ErrorKind::NotFound {
        VM_DISK_MISSING
    } else {
        VM_DISK_BAD
    };
    AdminRefusal::new(code, format!("{what} {name}: {e}"))
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

/// `openat` with no link followed, no FIFO blocking, close-on-exec.
fn open_at(dir: &OwnedFd, name: &str, flags: libc::c_int, mode: libc::mode_t) -> Result<File, AdminRefusal> {
    let c = cstr(name)?;
    // SAFETY: a valid dir fd and C string; the fd is owned below.
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c.as_ptr(),
            flags | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
            mode as libc::c_uint,
        )
    };
    if fd < 0 {
        return Err(err("open", name));
    }
    // SAFETY: a fresh fd nothing else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn dir_at(dir: &OwnedFd, name: &str) -> Result<OwnedFd, AdminRefusal> {
    Ok(OwnedFd::from(open_at(dir, name, libc::O_RDONLY | libc::O_DIRECTORY, 0)?))
}

fn me() -> u32 {
    // SAFETY: plain getter.
    unsafe { libc::geteuid() }
}

/// Root's group (0 in production; the test's own group in tests).
fn my_gid() -> u32 {
    // SAFETY: plain getter.
    unsafe { libc::getegid() }
}

/// Root's, and not group or other writable.
fn roots(m: &std::fs::Metadata, name: &str) -> Result<(), AdminRefusal> {
    if m.uid() != me() || m.mode() & 0o022 != 0 {
        return Err(bad(format!("{name}: must be root's and not group or other writable")));
    }
    Ok(())
}

fn meta(f: &impl AsRawFd, name: &str) -> Result<std::fs::Metadata, AdminRefusal> {
    // SAFETY: borrow the fd for one fstat; ManuallyDrop never closes it.
    let f = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(f.as_raw_fd()) });
    f.metadata().map_err(|e| bad(format!("stat {name}: {e}")))
}

#[cfg(target_os = "linux")]
const PASS_THROUGH: libc::c_int = libc::O_PATH;
#[cfg(not(target_os = "linux"))]
const PASS_THROUGH: libc::c_int = libc::O_RDONLY;

/// Walk an absolute path from `/`, one no-follow component at a time.
/// Components from `trusted_from` on (an index into the components) must
/// be root's and not group or other writable.
fn walk(path: &Path, trusted_from: usize) -> Result<OwnedFd, AdminRefusal> {
    if !path.is_absolute() {
        return Err(bad(format!("{}: not absolute", path.display())));
    }
    let root = CString::new("/").expect("no NUL");
    // SAFETY: a valid C string; the fd is owned below.
    let fd = unsafe { libc::open(root.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(err("open", "/"));
    }
    // SAFETY: a fresh fd nothing else owns.
    let mut cur = unsafe { OwnedFd::from_raw_fd(fd) };
    for (i, c) in path.components().skip(1).enumerate() {
        let Component::Normal(n) = c else {
            return Err(bad(format!("{}: only plain names", path.display())));
        };
        let n = n.to_str().ok_or_else(|| bad(format!("{}: not UTF-8", path.display())))?;
        if i + 1 >= trusted_from {
            cur = dir_at(&cur, n)?;
            roots(&meta(&cur, n)?, n)?;
        } else {
            // Above data_dir: only passed through, so search permission is
            // enough (O_PATH); still never a link.
            cur = OwnedFd::from(open_at(&cur, n, PASS_THROUGH | libc::O_DIRECTORY, 0)?);
        }
    }
    Ok(cur)
}

fn depth(p: &Path) -> usize {
    p.components().count() - 1
}

/// `mkdirat` (`EEXIST` fine unless `fresh`), then open it no-follow and
/// check it is root's.
fn mkdir_at(dir: &OwnedFd, name: &str, mode: libc::mode_t, fresh: bool) -> Result<OwnedFd, AdminRefusal> {
    let c = cstr(name)?;
    // SAFETY: a valid dir fd and C string.
    if unsafe { libc::mkdirat(dir.as_raw_fd(), c.as_ptr(), mode) } != 0 {
        if errno() != libc::EEXIST {
            return Err(err("mkdir", name));
        }
        if fresh {
            return Err(AdminRefusal::new(VM_KEY_IN_USE, format!("{name} exists")));
        }
    }
    let d = dir_at(dir, name)?;
    // SAFETY: a valid fd.
    if fresh && unsafe { libc::fchmod(d.as_raw_fd(), mode) } != 0 {
        return Err(err("chmod", name));
    }
    roots(&meta(&d, name)?, name)?;
    Ok(d)
}

fn fchown(f: &impl AsRawFd, uid: u32, gid: u32, mode: libc::mode_t, name: &str) -> Result<(), AdminRefusal> {
    // SAFETY: a valid fd.
    if unsafe { libc::fchown(f.as_raw_fd(), uid, gid) } != 0 {
        return Err(err("chown", name));
    }
    // SAFETY: a valid fd.
    if unsafe { libc::fchmod(f.as_raw_fd(), mode) } != 0 {
        return Err(err("chmod", name));
    }
    Ok(())
}

fn id_of(m: &std::fs::Metadata) -> FileId {
    super::vmimage::id_of(m)
}

/// Open a source file no-follow: a regular file, not group or other
/// writable.
fn source(dir: &OwnedFd, name: &str) -> Result<(File, std::fs::Metadata), AdminRefusal> {
    let f = open_at(dir, name, libc::O_RDONLY, 0)?;
    let m = meta(&f, name)?;
    if !m.is_file() || m.mode() & 0o022 != 0 {
        return Err(bad(format!("{name}: a regular file, not group or other writable")));
    }
    Ok((f, m))
}

/// An account cache to copy from: as [`source`], or root's and writable
/// by its group only, as one in another VM's use is (`root:gid` 0660);
/// the copy is a snapshot of it ([K5-5]).
fn cache_source(dir: &OwnedFd, name: &str) -> Result<(File, std::fs::Metadata), AdminRefusal> {
    let f = open_at(dir, name, libc::O_RDONLY, 0)?;
    let m = meta(&f, name)?;
    let in_use = m.uid() == me() && m.mode() & 0o7777 == 0o660;
    if !m.is_file() || (m.mode() & 0o022 != 0 && !in_use) {
        return Err(bad(format!("{name}: a regular file, not other writable")));
    }
    Ok((f, m))
}

/// `linkat` without following, then check the new name is that inode.
fn link_into(src_dir: &OwnedFd, src: &str, src_meta: &std::fs::Metadata, jail: &OwnedFd, name: &str) -> Result<File, AdminRefusal> {
    let (s, d) = (cstr(src)?, cstr(name)?);
    // SAFETY: valid dir fds and C strings; flags 0: never follow.
    if unsafe { libc::linkat(src_dir.as_raw_fd(), s.as_ptr(), jail.as_raw_fd(), d.as_ptr(), 0) } != 0 {
        return Err(err("link", name));
    }
    let f = open_at(jail, name, libc::O_RDONLY, 0)?;
    let m = meta(&f, name)?;
    if (m.dev(), m.ino()) != (src_meta.dev(), src_meta.ino()) {
        return Err(bad(format!("{name}: not the file root checked")));
    }
    Ok(f)
}

/// Copy `src` into a new `name` in `dir`: a reflink where the filesystem
/// has them. Returns whether it had to copy the bytes.
fn clone_into(src: &File, dir: &OwnedFd, name: &str, uid: u32, gid: u32, mode: libc::mode_t) -> Result<bool, AdminRefusal> {
    let mut dst = open_at(dir, name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
    let copied = reflink_or_copy(src, &mut dst).map_err(|e| bad(format!("copy into {name}: {e}")))?;
    dst.sync_all().map_err(|e| bad(format!("sync {name}: {e}")))?;
    fchown(&dst, uid, gid, mode, name)?;
    Ok(copied)
}

#[cfg(target_os = "linux")]
fn reflink_or_copy(src: &File, dst: &mut File) -> std::io::Result<bool> {
    const FICLONE: libc::c_ulong = 0x4004_9409;
    // SAFETY: two valid fds.
    if unsafe { libc::ioctl(dst.as_raw_fd(), FICLONE as _, src.as_raw_fd()) } == 0 {
        return Ok(false);
    }
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EOPNOTSUPP) | Some(libc::EXDEV) | Some(libc::EINVAL) | Some(libc::ENOTTY) => {}
        _ => return Err(e),
    }
    let mut s = src;
    std::io::copy(&mut s, dst)?;
    Ok(true)
}

#[cfg(not(target_os = "linux"))]
fn reflink_or_copy(src: &File, dst: &mut File) -> std::io::Result<bool> {
    let mut s = src;
    std::io::copy(&mut s, dst)?;
    Ok(true)
}

/// What [`prepare`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prepared {
    /// Drives copied byte for byte (no reflinks on this filesystem).
    pub copied: Vec<String>,
    /// Caches made from the template (an account's first use).
    pub new_caches: Vec<String>,
}

/// The account cache files `plan` hands the VM: record them in the lease
/// before [`prepare`].
pub fn kept_paths(plan: &VmPlan) -> Vec<PathBuf> {
    plan.disks.iter().filter(|d| d.keep).map(|d| d.source.clone()).collect()
}

/// A source path's folder and name, the folder walked from `/` and
/// trusted from `data_dir` down.
fn split_under(p: &Path, data_dir: &Path) -> Result<(OwnedFd, String), AdminRefusal> {
    if !p.starts_with(data_dir) || p.components().any(|c| !matches!(c, Component::RootDir | Component::Normal(_))) {
        return Err(bad(format!("{}: not under {}", p.display(), data_dir.display())));
    }
    let parent = p.parent().ok_or_else(|| bad("no parent"))?;
    let name = p.file_name().and_then(|n| n.to_str()).ok_or_else(|| bad("no file name"))?;
    Ok((walk(parent, depth(data_dir))?, name.to_string()))
}

/// The image file `p` (kernel or a read-only drive) and its verified id.
fn image_id(image: &VerifiedImage, p: &Path) -> Result<FileId, AdminRefusal> {
    let ids = image.file_ids();
    [(image.kernel(), ids[0]), (image.rootfs(), ids[1]), (image.toolchain(), ids[2])]
        .into_iter()
        .find(|(q, _)| *q == p)
        .map(|(_, id)| id)
        .ok_or_else(|| bad(format!("{}: not a file of the verified image", p.display())))
}

/// Fill the jail for `plan` (see the module doc). On an error the caller
/// runs [`teardown`].
pub fn prepare(data_dir: &Path, plan: &VmPlan, image: &VerifiedImage, uids: VmUids, vm_json: &[u8], q: &dyn VmQuota) -> Result<Prepared, AdminRefusal> {
    let key_dir = plan.jail_root.parent().ok_or_else(|| bad("jail_root"))?;
    let key = key_dir.file_name().and_then(|n| n.to_str()).ok_or_else(|| bad("jail key"))?;
    if plan.jail_root != data_dir.join("jail").join("firecracker").join(key).join("root") {
        return Err(bad("the jail is not where root keeps jails"));
    }
    // The quota, before any file of the VM exists.
    let budget = budget(data_dir, plan, image, vm_json.len() as u64)?;
    for (kind, id) in [(QuotaKind::Project, uids.gid), (QuotaKind::User, uids.vmm)] {
        let held = q.held(kind, id).map_err(bad)?;
        if held != 0 {
            return Err(AdminRefusal::new(VM_QUOTA_BUSY, format!("{kind:?} {id} already holds {held} bytes")));
        }
    }
    q.set_limit(QuotaKind::Project, uids.gid, budget).map_err(bad)?;
    q.set_limit(QuotaKind::User, uids.vmm, VMM_USER_QUOTA).map_err(bad)?;
    let data = walk(data_dir, depth(data_dir))?;
    let jail_base = mkdir_at(&data, "jail", 0o711, false)?;
    let fc = mkdir_at(&jail_base, "firecracker", 0o700, false)?;
    let kd = mkdir_at(&fc, key, 0o700, true)?;
    let jail = mkdir_at(&kd, "root", 0o750, true)?;
    q.set_project(&jail, uids.gid).map_err(bad)?;
    fchown(&jail, uids.vmm, uids.gid, 0o750, "root")?;

    let mut out = Prepared::default();
    // The kernel: a copy of the verified file, readable by the VM's group.
    let (kdir, kname) = split_under(image.kernel(), data_dir)?;
    let (kf, km) = source(&kdir, &kname)?;
    if id_of(&km) != image_id(image, image.kernel())? {
        return Err(bad("vmlinux changed since root verified it"));
    }
    if clone_into(&kf, &jail, "vmlinux", me(), uids.gid, 0o440)? {
        out.copied.push("vmlinux".into());
    }
    in_project(q, &jail, "vmlinux", uids.gid)?;

    for d in &plan.disks {
        attach(data_dir, d, image, uids, &jail, &mut out, q)?;
    }

    let mut f = open_at(&jail, "vm.json", libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
    q.set_project(&f, uids.gid).map_err(bad)?;
    std::io::Write::write_all(&mut f, vm_json).map_err(|e| bad(format!("write vm.json: {e}")))?;
    f.sync_all().map_err(|e| bad(format!("sync vm.json: {e}")))?;
    fchown(&f, me(), uids.gid, 0o440, "vm.json")?;
    File::from(jail).sync_all().map_err(|e| bad(format!("sync the jail: {e}")))?;
    Ok(out)
}

/// Put `name` in `dir` (just made by root) in project `id`.
fn in_project(q: &dyn VmQuota, dir: &OwnedFd, name: &str, id: u32) -> Result<(), AdminRefusal> {
    let f = open_at(dir, name, libc::O_RDONLY, 0)?;
    q.set_project(&f, id).map_err(bad)
}

/// The size of a file the plan copies or links in; a cache not made yet
/// is the template's size.
fn source_size(data_dir: &Path, p: &Path) -> Result<u64, AdminRefusal> {
    let cache = p.starts_with(data_dir.join("caches"));
    let r = split_under(p, data_dir).and_then(|(dir, name)| if cache { cache_source(&dir, &name) } else { source(&dir, &name) });
    match r {
        Ok((_, m)) => Ok(m.size()),
        Err(e) if e.code == VM_DISK_MISSING && cache => {
            let tdir = walk(&data_dir.join("templates"), depth(data_dir))?;
            Ok(source(&tdir, CACHE_TEMPLATE)?.1.size())
        }
        Err(e) => Err(e),
    }
}

/// The VM's project limit: what root puts in the jail, at its apparent
/// size, plus [`PROJECT_HEADROOM`].
fn budget(data_dir: &Path, plan: &VmPlan, image: &VerifiedImage, vm_json: u64) -> Result<u64, AdminRefusal> {
    let mut sum = PROJECT_HEADROOM + vm_json + source_size(data_dir, image.kernel())?;
    for d in &plan.disks {
        sum = sum.saturating_add(source_size(data_dir, &d.source)?);
    }
    Ok(sum)
}

fn attach(data_dir: &Path, d: &DiskPlan, image: &VerifiedImage, uids: VmUids, jail: &OwnedFd, out: &mut Prepared, q: &dyn VmQuota) -> Result<(), AdminRefusal> {
    let name = d.jail_name.as_str();
    if d.keep {
        // The account's cache itself. Its folders are made on first use.
        let caches = data_dir.join("caches");
        let rel = d
            .source
            .strip_prefix(&caches)
            .map_err(|_| bad(format!("{}: not a cache path", d.source.display())))?;
        let parts: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str().unwrap_or("")).collect();
        let [acct, ws, file] = parts[..] else {
            return Err(bad(format!("{}: caches/<account>/<workspace>/<name>", d.source.display())));
        };
        let data = walk(data_dir, depth(data_dir))?;
        let mut dir = mkdir_at(&data, "caches", 0o700, false)?;
        for p in [acct, ws] {
            dir = mkdir_at(&dir, p, 0o700, false)?;
        }
        let (f, m) = match cache_source(&dir, file) {
            Ok(x) => x,
            Err(e) if e.code == VM_DISK_MISSING => {
                let tdir = walk(&data_dir.join("templates"), depth(data_dir))?;
                let (t, tm) = source(&tdir, CACHE_TEMPLATE)?;
                roots(&tm, CACHE_TEMPLATE)?;
                if clone_into(&t, &dir, file, me(), my_gid(), 0o600)? {
                    out.copied.push(format!("{file} (new)"));
                }
                out.new_caches.push(d.drive_id.clone());
                source(&dir, file)?
            }
            Err(e) => return Err(e),
        };
        // Not handed back to root (root:root 0600, one name): another VM
        // holds it, or a release didn't finish (the caller attaches a copy).
        if !handed_back(&m) {
            return Err(AdminRefusal::new(VM_DISK_BAD, format!("cache {file} is in use")));
        }
        // Into the VM's project first: a link across projects is EXDEV.
        q.set_project(&f, uids.gid).map_err(bad)?;
        link_into(&dir, file, &m, jail, name)?;
        fchown(&f, me(), uids.gid, 0o660, name)?;
        return Ok(());
    }
    let (dir, file) = split_under(&d.source, data_dir)?;
    let (f, m) = if d.source.starts_with(data_dir.join("caches")) {
        cache_source(&dir, &file)?
    } else {
        source(&dir, &file)?
    };
    let from_image = d.source.starts_with(data_dir.join("images"));
    if (d.read_only || from_image) && id_of(&m) != image_id(image, &d.source)? {
        // Only a verified image file goes in read-only.
        return Err(bad(format!("{file} changed since root verified it")));
    }
    // Root's either way (its owner could take it out of the project); the
    // VM's group may read, and write unless read-only.
    let mode = if d.read_only { 0o440 } else { 0o660 };
    if clone_into(&f, jail, name, me(), uids.gid, mode)? {
        out.copied.push(d.drive_id.clone());
    }
    in_project(q, jail, name, uids.gid)
}

/// A cache root holds alone: root's own user and group, 0600, one name.
pub fn handed_back(m: &std::fs::Metadata) -> bool {
    m.uid() == me() && m.gid() == my_gid() && m.mode() & 0o7777 == 0o600 && m.nlink() == 1
}

/// Names in a folder (no `.`, `..`), read through its fd.
fn names(dir: &OwnedFd) -> Result<Vec<CString>, AdminRefusal> {
    // SAFETY: dup a valid fd for fdopendir, which then owns the copy.
    let dupfd = unsafe { libc::fcntl(dir.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dupfd < 0 {
        return Err(err("dup", "a jail folder"));
    }
    // SAFETY: a valid fd; closedir below closes it.
    let d = unsafe { libc::fdopendir(dupfd) };
    if d.is_null() {
        // SAFETY: still ours on failure.
        unsafe { libc::close(dupfd) };
        return Err(err("read", "a jail folder"));
    }
    // SAFETY: rewind: a dup shares the offset with `dir`.
    unsafe { libc::rewinddir(d) };
    let mut out = Vec::new();
    loop {
        // SAFETY: a valid DIR*.
        let e = unsafe { libc::readdir(d) };
        if e.is_null() {
            break;
        }
        // SAFETY: readdir's entry holds a NUL-terminated name.
        let n = unsafe { CStr::from_ptr((*e).d_name.as_ptr()) };
        if n.to_bytes() != b"." && n.to_bytes() != b".." {
            out.push(n.to_owned());
        }
        if out.len() > TREE_ENTRIES_MAX {
            break;
        }
    }
    // SAFETY: a valid DIR*, closed once.
    unsafe { libc::closedir(d) };
    Ok(out)
}

/// Delete everything in `dir`, depth-first, never following a link.
fn empty(dir: &OwnedFd, depth: usize, count: &mut usize) -> Result<(), String> {
    if depth > TREE_DEPTH_MAX {
        return Err(format!("the jail is over {TREE_DEPTH_MAX} folders deep"));
    }
    for n in names(dir).map_err(|e| e.message)? {
        *count += 1;
        if *count > TREE_ENTRIES_MAX {
            return Err(format!("the jail holds over {TREE_ENTRIES_MAX} entries"));
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid dir fd, C string and out-pointer.
        if unsafe { libc::fstatat(dir.as_raw_fd(), n.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
            return Err(format!("stat {n:?}: {}", std::io::Error::last_os_error()));
        }
        let is_dir = st.st_mode & libc::S_IFMT == libc::S_IFDIR;
        if is_dir {
            // SAFETY: a valid dir fd and C string; owned below.
            let fd = unsafe {
                libc::openat(
                    dir.as_raw_fd(),
                    n.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return Err(format!("open {n:?}: {}", std::io::Error::last_os_error()));
            }
            // SAFETY: a fresh fd nothing else owns.
            let sub = unsafe { OwnedFd::from_raw_fd(fd) };
            empty(&sub, depth + 1, count)?;
        }
        // SAFETY: a valid dir fd and C string.
        if unsafe { libc::unlinkat(dir.as_raw_fd(), n.as_ptr(), if is_dir { libc::AT_REMOVEDIR } else { 0 }) } != 0 {
            return Err(format!("remove {n:?}: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

/// Release (and a failed [`prepare`]): delete `key`'s jail, then give
/// `kept` back to root (project 0, each cut back to its attach-time size
/// if the VMM grew it, root's 0600), then clear `uids`' two limits (see
/// the module doc). Call it only once the VM's units are gone and no
/// process runs as its ids. Says what it did to each kept file.
pub fn teardown(data_dir: &Path, key: &str, kept: &[(PathBuf, u64)], uids: VmUids, q: &dyn VmQuota) -> Result<Vec<String>, String> {
    let mut errs = Vec::new();
    let mut notes = Vec::new();
    let r = (|| -> Result<(), String> {
        let fc = match walk(&data_dir.join("jail").join("firecracker"), depth(data_dir)) {
            Err(e) if e.code == VM_DISK_MISSING => return Ok(()),
            r => r.map_err(|e| e.message)?,
        };
        let kd = match dir_at(&fc, key) {
            Err(e) if e.code == VM_DISK_MISSING => return Ok(()),
            r => r.map_err(|e| e.message)?,
        };
        empty(&kd, 0, &mut 0)?;
        drop(kd);
        let c = cstr(key).map_err(|e| e.message)?;
        // SAFETY: a valid dir fd and C string.
        if unsafe { libc::unlinkat(fc.as_raw_fd(), c.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
            return Err(format!("remove {key}: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    })();
    if let Err(e) = r {
        errs.push(format!("delete the jail: {e}"));
    }
    // Kept files go back even if the tree didn't: the VM is gone either way.
    for (k, size) in kept {
        let r = (|| -> Result<(), AdminRefusal> {
            let (dir, name) = split_under(k, &data_dir.join("caches"))?;
            let f = match open_at(&dir, &name, libc::O_RDONLY, 0) {
                Err(e) if e.code == VM_DISK_MISSING => return Ok(()),
                r => r?,
            };
            let m = meta(&f, &name)?;
            if !m.is_file() {
                return Err(bad(format!("{name}: not a regular file")));
            }
            let was = (m.uid(), m.gid());
            q.set_project(&f, 0).map_err(bad)?;
            if m.size() > *size {
                let w = open_at(&dir, &name, libc::O_WRONLY, 0)?;
                // SAFETY: a valid fd.
                if unsafe { libc::ftruncate(w.as_raw_fd(), *size as libc::off_t) } != 0 {
                    return Err(err("truncate", &name));
                }
                notes.push(format!("{}: grew to {} bytes during the VM, cut back to {size}", k.display(), m.size()));
            }
            fchown(&f, me(), my_gid(), 0o600, &name)?;
            if was != (me(), my_gid()) {
                notes.push(format!("{}: given back to root (was {}:{})", k.display(), was.0, was.1));
            }
            Ok(())
        })();
        if let Err(e) = r {
            errs.push(format!("give back {}: {}", k.display(), e.message));
        }
    }
    // Last, and only once everything above is done.
    if errs.is_empty() {
        for (kind, id) in [(QuotaKind::Project, uids.gid), (QuotaKind::User, uids.vmm)] {
            if let Err(e) = q.set_limit(kind, id, 0) {
                errs.push(e);
            }
        }
    }
    if errs.is_empty() {
        Ok(notes)
    } else {
        Err(errs.join("; "))
    }
}

// Linux only: pool hosts are Linux, and macOS stamps new files with an
// xattr a moment later (moving their ctime), which an identity test can't pin.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::super::vmquota::testing::Recorded;
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const KEY: &str = "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1";

    struct Fx {
        data: PathBuf,
        image: VerifiedImage,
        uids: VmUids,
        q: Recorded,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.data.parent().unwrap());
        }
    }

    fn put(p: &Path, b: &[u8], mode: u32) {
        std::fs::write(p, b).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn mkdir(p: &Path, mode: u32) {
        std::fs::create_dir_all(p).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    fn fx(tag: &str) -> Fx {
        // Canonical: on macOS the temp dir is under a /var link.
        fx_in(&std::env::temp_dir().canonicalize().unwrap(), tag)
    }

    fn fx_in(base: &Path, tag: &str) -> Fx {
        let top = base.join(format!("k2-vmdisk-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        mkdir(&top, 0o755);
        let data = top.join("srv");
        let img = data.join("images").join("2026.12.03-1");
        for d in [data.clone(), data.join("images"), img.clone(), data.join("templates")] {
            mkdir(&d, 0o755);
        }
        put(&img.join("vmlinux"), b"kernel", 0o644);
        put(&img.join("rootfs.ext4"), &[1u8; 4096], 0o644);
        put(&img.join("toolchain.ext4"), &[2u8; 4096], 0o644);
        put(&data.join("templates").join("scratch-m.ext4"), &[0u8; 4096], 0o644);
        put(&data.join("templates").join(CACHE_TEMPLATE), &[0u8; 2048], 0o600);
        let id = |n: &str| super::super::vmimage::id_of(&std::fs::metadata(img.join(n)).unwrap());
        let image = VerifiedImage::from_checked_manifest(
            "2026.12.03-1",
            &img,
            super::super::vmimage::GUEST_CMDLINE,
            [id("vmlinux"), id("rootfs.ext4"), id("toolchain.ext4")],
        );
        // SAFETY: plain getters. Unprivileged tests "hand" files to themselves.
        let (u, g) = unsafe { (libc::geteuid(), libc::getegid()) };
        Fx {
            data,
            image,
            uids: VmUids { vmm: u, worker: u, gid: g },
            q: Recorded::default(),
        }
    }

    fn disk(id: &str, source: PathBuf, jail: &str, ro: bool, keep: bool) -> DiskPlan {
        DiskPlan {
            drive_id: id.into(),
            source,
            jail_name: jail.into(),
            read_only: ro,
            keep,
        }
    }

    fn plan(f: &Fx) -> VmPlan {
        VmPlan {
            unit: format!("k2vm-{KEY}.service"),
            jail_root: f.data.join("jail/firecracker").join(KEY).join("root"),
            disks: vec![
                disk("rootfs", f.image.rootfs().into(), "rootfs.ext4", false, false),
                disk("toolchain", f.image.toolchain().into(), "toolchain.ext4", true, false),
                disk("scratch", f.data.join("templates/scratch-m.ext4"), "scratch.ext4", false, false),
                disk("cache0", f.data.join("caches/acct-42/0123456789abcdef/cargo.ext4"), "cache0.ext4", false, true),
            ],
            tap: None,
            mac: None,
            vm_config: serde_json::json!({}),
            argv: vec![],
            runtime_secs: 60,
        }
    }

    /// The kept caches at the template's size (2048).
    fn sized(p: &VmPlan) -> Vec<(PathBuf, u64)> {
        kept_paths(p).into_iter().map(|k| (k, 2048)).collect()
    }

    fn mode(p: &Path) -> u32 {
        std::fs::symlink_metadata(p).unwrap().mode() & 0o7777
    }

    fn ino(p: &Path) -> u64 {
        std::fs::symlink_metadata(p).unwrap().ino()
    }

    #[test]
    fn prepare_fills_the_jail_and_teardown_empties_it() {
        let f = fx("fill");
        let p = plan(&f);
        let got = prepare(&f.data, &p, &f.image, f.uids, b"{\"vm\":1}", &f.q).unwrap();
        assert_eq!(got.new_caches, vec!["cache0".to_string()]);
        let j = &p.jail_root;
        let mut names: Vec<String> = std::fs::read_dir(j).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["cache0.ext4", "rootfs.ext4", "scratch.ext4", "toolchain.ext4", "vm.json", "vmlinux"]);
        // Every image file is a copy, never the image's own inode.
        for (n, src) in [
            ("vmlinux", f.image.kernel()),
            ("toolchain.ext4", f.image.toolchain()),
            ("rootfs.ext4", f.image.rootfs()),
        ] {
            assert_ne!(ino(&j.join(n)), ino(src), "{n}");
            assert_eq!(std::fs::read(j.join(n)).unwrap(), std::fs::read(src).unwrap(), "{n}");
        }
        assert_eq!((mode(&j.join("vmlinux")), mode(&j.join("toolchain.ext4"))), (0o440, 0o440));
        // Writable disks are root's, written through the VM's group: the
        // VMM owns none, so it can't take one out of the project.
        assert_eq!((mode(&j.join("rootfs.ext4")), mode(&j.join("scratch.ext4"))), (0o660, 0o660));
        // The quota: both limits, the jail and every file in the project.
        let (u, g) = (f.uids.vmm, f.uids.gid);
        let budget = PROJECT_HEADROOM + 8 + 6 + 3 * 4096 + 2048;
        assert_eq!(f.q.limit_of(QuotaKind::Project, g), Some(budget));
        assert_eq!(f.q.limit_of(QuotaKind::User, u), Some(VMM_USER_QUOTA));
        for n in ["", "vmlinux", "rootfs.ext4", "toolchain.ext4", "scratch.ext4", "cache0.ext4", "vm.json"] {
            assert_eq!(f.q.project_of(ino(&j.join(n))), Some(g), "{n:?} in the VM's project");
        }
        // A second VM's prepare finds the image as root verified it.
        let ids = f.image.file_ids();
        assert_eq!(super::super::vmimage::id_of(&std::fs::metadata(f.image.toolchain()).unwrap()), ids[2]);
        assert_eq!(mode(&j.join("vm.json")), 0o440);
        assert_eq!(mode(j), 0o750);
        assert_eq!(mode(j.parent().unwrap()), 0o700);
        // The cache is the account's file itself, made from the template.
        let cache = f.data.join("caches/acct-42/0123456789abcdef/cargo.ext4");
        assert_eq!(ino(&j.join("cache0.ext4")), ino(&cache));
        assert_eq!(std::fs::read(&cache).unwrap(), vec![0u8; 2048]);
        assert_eq!(kept_paths(&p), vec![cache.clone()]);
        assert_eq!(mode(&cache), 0o660);
        // The VMM leaves things behind: a set-id bit, links out, folders, a FIFO.
        // (Compute job units refuse set-id bits, RestrictSUIDSGID: then a
        // loose mode stands in.)
        let c0 = j.join("cache0.ext4");
        std::fs::set_permissions(&c0, std::fs::Permissions::from_mode(0o4755))
            .or_else(|_| std::fs::set_permissions(&c0, std::fs::Permissions::from_mode(0o755)))
            .unwrap();
        std::os::unix::fs::symlink(f.image.rootfs(), j.join("out")).unwrap();
        mkdir(&j.join("a/b/c"), 0o700);
        std::os::unix::fs::symlink(&f.data, j.join("a/b/c/data")).unwrap();
        let fifo = CString::new(j.join("a/fifo").to_str().unwrap()).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        // And it grew its cache past the end (it owns it while it runs).
        std::fs::OpenOptions::new().append(true).open(&c0).unwrap().set_len(1 << 20).unwrap();
        let notes = teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
        assert!(notes.iter().any(|n| n.contains("cut back to 2048")), "{notes:?}");
        assert_eq!(std::fs::metadata(&cache).unwrap().len(), 2048);
        assert!(!j.parent().unwrap().exists());
        assert_eq!(mode(&cache), 0o600, "given back, the set-id bit gone");
        assert_eq!(f.q.project_of(ino(&cache)), Some(0), "back in project 0");
        assert_eq!(f.q.limit_of(QuotaKind::Project, g), Some(0), "cleared");
        assert_eq!(f.q.limit_of(QuotaKind::User, u), Some(0), "cleared");
        assert_eq!(std::fs::read(&cache).unwrap(), vec![0u8; 2048], "kept");
        assert!(
            f.image.rootfs().exists() && f.data.join("templates").exists(),
            "nothing a link pointed at was touched"
        );
        // Again: nothing to do.
        teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
        // The next job of the account gets the same cache back.
        let got = prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap();
        assert!(got.new_caches.is_empty());
        teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
    }

    #[test]
    fn a_key_with_a_jail_is_refused() {
        let f = fx("again");
        let p = plan(&f);
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap();
        assert_eq!(prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap_err().code, VM_KEY_IN_USE);
        teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
    }

    #[test]
    fn an_image_file_changed_after_its_check_is_refused() {
        let f = fx("swap");
        let p = plan(&f);
        let tc = f.image.toolchain().to_path_buf();
        std::fs::remove_file(&tc).unwrap();
        // Past the kernel's coarse timestamp tick: a file made again within
        // one tick can reuse the inode number and times (see id_of).
        std::thread::sleep(std::time::Duration::from_millis(50));
        put(&tc, &[2u8; 4096], 0o644);
        let e = prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap_err();
        assert!(e.message.contains("changed since root verified it"), "{e:?}");
        teardown(&f.data, KEY, &[], f.uids, &f.q).unwrap();
    }

    #[test]
    fn links_anywhere_on_the_way_are_refused_not_followed() {
        let f = fx("links");
        let p = plan(&f);
        // A planted link where the account's cache folder goes.
        let elsewhere = f.data.parent().unwrap().join("elsewhere");
        mkdir(&elsewhere, 0o755);
        mkdir(&f.data.join("caches"), 0o700);
        std::os::unix::fs::symlink(&elsewhere, f.data.join("caches/acct-42")).unwrap();
        assert!(prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).is_err());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "nothing made through the link");
        teardown(&f.data, KEY, &[], f.uids, &f.q).unwrap();
        std::fs::remove_file(f.data.join("caches/acct-42")).unwrap();
        // The data folder reached through a link.
        let via = f.data.parent().unwrap().join("via");
        std::os::unix::fs::symlink(&f.data, &via).unwrap();
        let mut p2 = plan(&f);
        p2.jail_root = via.join("jail/firecracker").join(KEY).join("root");
        assert!(prepare(&via, &p2, &f.image, f.uids, b"{}", &f.q).is_err());
        // A loose folder below data_dir.
        std::fs::set_permissions(f.data.join("templates"), std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap_err().code, VM_DISK_BAD);
        teardown(&f.data, KEY, &[], f.uids, &f.q).unwrap();
        std::fs::set_permissions(f.data.join("templates"), std::fs::Permissions::from_mode(0o755)).unwrap();
        // A jail somewhere other than root's jails.
        let mut p3 = plan(&f);
        p3.jail_root = f.data.join("caches").join(KEY).join("root");
        assert_eq!(prepare(&f.data, &p3, &f.image, f.uids, b"{}", &f.q).unwrap_err().code, VM_DISK_BAD);
        // A source outside data_dir.
        let mut p4 = plan(&f);
        p4.disks[2].source = elsewhere.join("x.ext4");
        assert_eq!(prepare(&f.data, &p4, &f.image, f.uids, b"{}", &f.q).unwrap_err().code, VM_DISK_BAD);
        teardown(&f.data, KEY, &[], f.uids, &f.q).unwrap();
    }

    #[test]
    fn a_cache_in_use_is_not_attached_twice() {
        let f = fx("busy");
        let p = plan(&f);
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap();
        // A second VM of the same account while the first holds it.
        let mut p2 = plan(&f);
        p2.jail_root = f.data.join("jail/firecracker/other-g1/root");
        let e = prepare(&f.data, &p2, &f.image, f.uids, b"{}", &f.q).unwrap_err();
        assert!(e.message.contains("in use"), "{e:?}");
        teardown(&f.data, "other-g1", &[], f.uids, &f.q).unwrap();
        // A throwaway copy instead (the caller's choice, [K5-5]).
        p2.disks[3].keep = false;
        prepare(&f.data, &p2, &f.image, f.uids, b"{}", &f.q).unwrap();
        let j2 = &p2.jail_root;
        assert_ne!(ino(&j2.join("cache0.ext4")), ino(&p.disks[3].source));
        teardown(&f.data, "other-g1", &[], f.uids, &f.q).unwrap();
        teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
    }

    #[test]
    fn teardown_stops_at_a_deep_tree_and_says_so() {
        let f = fx("deep");
        let p = plan(&f);
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap();
        let mut d = p.jail_root.clone();
        for _ in 0..(TREE_DEPTH_MAX + 2) {
            d = d.join("d");
        }
        mkdir(&d, 0o700);
        let e = teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap_err();
        assert!(e.contains("deep"), "{e}");
        assert_eq!(mode(&p.disks[3].source), 0o600, "the cache is given back even so");
        assert_eq!(f.q.project_of(ino(&p.disks[3].source)), Some(0));
        assert_ne!(f.q.limit_of(QuotaKind::Project, f.uids.gid), Some(0), "limits stay until the tree is gone");
        assert_ne!(f.q.limit_of(QuotaKind::User, f.uids.vmm), Some(0));
    }

    /// Checks, at each limit, that no file of the VM exists yet.
    struct BeforeFiles<'a> {
        q: &'a Recorded,
        key_dir: PathBuf,
        caches: PathBuf,
    }

    impl VmQuota for BeforeFiles<'_> {
        fn set_project(&self, fd: &dyn AsRawFd, id: u32) -> Result<(), String> {
            self.q.set_project(fd, id)
        }
        fn set_limit(&self, kind: QuotaKind, id: u32, bytes: u64) -> Result<(), String> {
            if bytes != 0 {
                assert!(!self.key_dir.exists() && !self.caches.exists(), "{kind:?} limit set after a file");
            }
            self.q.set_limit(kind, id, bytes)
        }
        fn used(&self, kind: QuotaKind, id: u32) -> Result<u64, String> {
            self.q.used(kind, id)
        }
        fn held(&self, kind: QuotaKind, id: u32) -> Result<u64, String> {
            self.q.held(kind, id)
        }
    }

    #[test]
    fn both_limits_are_set_before_any_file_of_the_vm() {
        let f = fx("order");
        let p = plan(&f);
        let q = BeforeFiles {
            q: &f.q,
            key_dir: p.jail_root.parent().unwrap().into(),
            caches: f.data.join("caches"),
        };
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &q).unwrap();
        assert_eq!(f.q.limits.borrow().len(), 2);
        teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
    }

    #[test]
    fn a_project_or_uid_that_already_holds_blocks_is_refused() {
        for kind in [QuotaKind::Project, QuotaKind::User] {
            let f = fx("held");
            let p = plan(&f);
            let id = if kind == QuotaKind::Project { f.uids.gid } else { f.uids.vmm };
            f.q.set_usage(kind, id, 4096);
            let e = prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap_err();
            assert_eq!(e.code, VM_QUOTA_BUSY, "{kind:?}: {e:?}");
            assert!(f.q.limits.borrow().is_empty(), "{kind:?}: no limit set");
            assert!(!f.data.join("jail").exists() && !f.data.join("caches").exists(), "{kind:?}: nothing made");
        }
    }

    #[test]
    fn a_cache_not_handed_back_is_not_attached() {
        let f = fx("loose");
        let p = plan(&f);
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap();
        // The tree gone but the cache never given back (a crash part way).
        let cache = p.disks[3].source.clone();
        std::fs::remove_dir_all(p.jail_root.parent().unwrap()).unwrap();
        assert_eq!((mode(&cache), std::fs::metadata(&cache).unwrap().nlink()), (0o660, 1));
        let e = prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap_err();
        assert!(e.message.contains("in use"), "{e:?}");
        // Release run again puts it right.
        teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
        assert_eq!(mode(&cache), 0o600);
        assert_eq!(f.q.project_of(ino(&cache)), Some(0));
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &f.q).unwrap();
        teardown(&f.data, KEY, &sized(&p), f.uids, &f.q).unwrap();
    }

    /// The root test's ids (`K2_VMW_TEST_IDS=worker:gid`, the VMM one
    /// below the worker; default the spike's ids on a pool host).
    fn root_test_ids() -> VmUids {
        let (w, g) = std::env::var("K2_VMW_TEST_IDS")
            .ok()
            .and_then(|v| v.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
            .unwrap_or((2_000_000_002u32, 2_000_000_000u32));
        VmUids { vmm: w - 1, worker: w, gid: g }
    }

    const CHILD: &str = "K2_VMQ_CHILD";

    /// Run `child` (a test below) as `uid` with the VM's gid as its only
    /// group, from folder `cwd` (entered as root, as the jailer's chroot
    /// is): what it printed, one `name=value` a line.
    fn as_ids(child: &str, uid: u32, gid: u32, cwd: &Path, arg: &Path) -> std::collections::BTreeMap<String, String> {
        use std::os::unix::process::CommandExt;
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", child, "--nocapture", "--test-threads=1"])
            .env_clear()
            .env(CHILD, arg)
            .current_dir(cwd);
        // SAFETY: only setgroups/setresgid/setresuid between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                let gs = [gid];
                if libc::setgroups(1, gs.as_ptr()) != 0 || libc::setresgid(gid, gid, gid) != 0 || libc::setresuid(uid, uid, uid) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let out = cmd.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        eprintln!("--- {child} as {uid}:{gid}\n{}{}", text, String::from_utf8_lossy(&out.stderr));
        text.lines()
            .filter_map(|l| l.split_once("K2VMQ ")?.1.split_once('='))
            .map(|(k, v)| (k.into(), v.into()))
            .collect()
    }

    /// Write 1 MiB at a time at `at` and on until refused (at most `cap`):
    /// bytes written, and the error.
    fn fill(f: &File, at: u64, cap: u64) -> (u64, String) {
        use std::os::unix::fs::FileExt;
        let buf = vec![7u8; 1 << 20];
        let mut done = 0u64;
        while done < cap {
            match f.write_at(&buf, at + done) {
                Ok(0) => return (done, "wrote 0".into()),
                Ok(n) => done += n as u64,
                Err(e) => return (done, format!("{:?}", e.raw_os_error().map(std::io::Error::from_raw_os_error).map(|e| e.kind()))),
            }
        }
        (done, "cap reached".into())
    }

    fn say(k: &str, v: impl std::fmt::Display) {
        println!("K2VMQ {k}={v}");
    }

    /// The VMM's side (run by the root test as the VMM's ids): `K2_VMQ_CHILD`
    /// is set; it runs in the jail's `root`, which it can't reach by path.
    #[test]
    fn vmm_side_of_the_root_quota_test() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let j = PathBuf::from(".");
        // A writable disk, written through the group, far past its end.
        let f = std::fs::OpenOptions::new().write(true).open(j.join("rootfs.ext4")).unwrap();
        let (n, e) = fill(&f, 50 << 30, 4 << 30);
        say("disk_bytes", n);
        say("disk_err", e);
        // It can't take the disk out of the project: not its owner.
        say("disk_chproj", super::super::vmquota::FsQuota::open(&j).unwrap().set_project(&f, 0).unwrap_err());
        // Its own folder it can: then what it makes there is held by the
        // user quota alone.
        let d = File::open(&j).unwrap();
        let q = super::super::vmquota::FsQuota::open(&j).unwrap();
        say("root_chproj", q.set_project(&d, 0).map(|()| "ok".to_string()).unwrap_or_else(|e| e));
        let x = std::fs::OpenOptions::new().write(true).create_new(true).open(j.join("x")).unwrap();
        let (n, e) = fill(&x, 0, 1 << 30);
        say("own_bytes", n);
        say("own_err", e);
    }

    /// The worker's side: `K2_VMQ_CHILD` is the data folder; it tries a
    /// disk in the jail and the account's cache by path.
    #[test]
    fn worker_side_of_the_root_quota_test() {
        let Some(data) = std::env::var_os(CHILD).map(PathBuf::from) else { return };
        let open = |p: PathBuf| {
            let r = std::fs::OpenOptions::new().read(true).write(true).open(p);
            r.map(|_| "opened".to_string()).unwrap_or_else(|e| format!("{:?}", e.kind()))
        };
        say("disk_open", open(data.join("jail/firecracker").join(KEY).join("root/rootfs.ext4")));
        say("cache_open", open(data.join("caches/acct-42/0123456789abcdef/cargo.ext4")));
    }

    /// The real quotas on the data volume (`K2_VMQ_DIR`, an XFS mounted
    /// with prjquota and usrquota), as root: run on a pool host (12-03).
    #[test]
    fn as_root_the_real_quotas_hold() {
        use super::super::vmquota::{mount_ready, project_of, FsQuota};
        let Some(base) = std::env::var_os("K2_VMQ_DIR").map(PathBuf::from) else {
            eprintln!("skipped: K2_VMQ_DIR (an XFS with prjquota and usrquota) is not set");
            return;
        };
        assert_eq!(me(), 0, "the root test needs root");
        let mut f = fx_in(&base, "root");
        f.uids = root_test_ids();
        let (u, g) = (f.uids.vmm, f.uids.gid);
        mount_ready(&f.data).unwrap();
        let q = FsQuota::open(&f.data).unwrap();
        assert_eq!(
            (q.used(QuotaKind::Project, g).unwrap(), q.used(QuotaKind::User, u).unwrap()),
            (0, 0),
            "ids in use on this box"
        );
        let p = plan(&f);
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &q).unwrap();
        let j = p.jail_root.clone();
        let cache = p.disks[3].source.clone();
        for n in ["", "vmlinux", "rootfs.ext4", "toolchain.ext4", "scratch.ext4", "cache0.ext4", "vm.json"] {
            assert_eq!(project_of(&File::open(j.join(n)).unwrap()).unwrap(), g, "{n:?}");
        }
        assert_eq!(project_of(&File::open(&cache).unwrap()).unwrap(), g, "the cache, linked in");
        let budget = PROJECT_HEADROOM + 2 + 6 + 3 * 4096 + 2048;
        eprintln!("project {g}: limit {budget} bytes; uid {u}: limit {VMM_USER_QUOTA}");

        let vmm = as_ids("admin::vmdisk::tests::vmm_side_of_the_root_quota_test", u, g, &j, &j);
        let disk: u64 = vmm["disk_bytes"].parse().unwrap();
        assert!(disk > 0 && disk <= budget, "{vmm:?}");
        assert!(vmm["disk_err"].contains("QuotaExceeded") || vmm["disk_err"].contains("StorageFull"), "{vmm:?}");
        assert!(vmm["disk_chproj"].contains("Operation not permitted"), "{vmm:?}");
        assert_eq!(vmm["root_chproj"], "ok", "its own folder: it may");
        let own: u64 = vmm["own_bytes"].parse().unwrap();
        assert!(own <= VMM_USER_QUOTA, "{vmm:?}");
        assert!(vmm["own_err"].contains("QuotaExceeded") || vmm["own_err"].contains("StorageFull"), "{vmm:?}");
        let held = q.used(QuotaKind::Project, g).unwrap();
        eprintln!("project {g} holds {held}; uid {u} holds {}", q.used(QuotaKind::User, u).unwrap());
        assert!(held <= budget);

        // The worker (in the VM's group) by path: the jail's key folder and
        // the caches are root's 0700. (Its unit also hides data_dir with
        // InaccessiblePaths=, checked apart on a pool host.)
        let w = as_ids(
            "admin::vmdisk::tests::worker_side_of_the_root_quota_test",
            f.uids.worker,
            g,
            Path::new("/"),
            &f.data,
        );
        assert_eq!(
            (w["disk_open"].as_str(), w["cache_open"].as_str()),
            ("PermissionDenied", "PermissionDenied"),
            "{w:?}"
        );

        // Release, in order: the cache root's again, in project 0.
        teardown(&f.data, KEY, &sized(&p), f.uids, &q).unwrap();
        assert_eq!(project_of(&File::open(&cache).unwrap()).unwrap(), 0);
        assert_eq!(mode(&cache), 0o600);
        // The next VM on the same ids at once: the volume may still be
        // freeing the last one's blocks (VmQuota::held waits for that).
        let raw = (q.used(QuotaKind::Project, g).unwrap(), q.used(QuotaKind::User, u).unwrap());
        let t = std::time::Instant::now();
        prepare(&f.data, &p, &f.image, f.uids, b"{}", &q).unwrap();
        eprintln!("just after the release {g}/{u} held {raw:?}; the next prepare took {:?}", t.elapsed());
        teardown(&f.data, KEY, &sized(&p), f.uids, &q).unwrap();
        assert_eq!(
            (q.held(QuotaKind::Project, g).unwrap(), q.held(QuotaKind::User, u).unwrap()),
            (0, 0),
            "all freed"
        );
    }
}
