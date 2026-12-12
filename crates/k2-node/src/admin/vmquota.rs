//! The per-VM disk quota, root side (pool PRD S2, step 8e3; the Steward's
//! rulings of 12-03).
//!
//! A VMM can pwrite past the end of a disk it may write, so each VM's disks
//! are held to an XFS **project quota**: the project id is the lease's VM
//! gid, its hard limit the disks' apparent sizes plus [`PROJECT_HEADROOM`],
//! set before any file of the VM exists ([`super::vmdisk::prepare`]). A
//! file's owner can change its project id without any capability
//! (`FS_IOC_FSSETXATTR`, seen on a pool host), so the disks are root's (`root:gid`
//! 0660) and the VMM owns none of them. The VMM does own its jail folder
//! (the jailer makes it so) and could re-project that; anything it creates
//! there is its uid's, so a small **user quota** on the VMM's uid
//! ([`VMM_USER_QUOTA`]) caps it whatever project it sets.
//!
//! Ready ([`mount_ready`]) reads the live mount: the data volume must be
//! XFS mounted with `prjquota` and `usrquota`, and the kernel must say
//! accounting and enforcement are on for both (`Q_XGETQSTAT`). Otherwise no
//! VM starts.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::Path;

/// Beside the disks' apparent sizes: the jail's small files and the
/// jailer's copy of the VMM binary.
pub const PROJECT_HEADROOM: u64 = 1 << 30;
/// The VMM's own files (its sockets, the jailer's copy of its binary).
pub const VMM_USER_QUOTA: u64 = 64 << 20;

/// Which quota.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuotaKind {
    Project,
    User,
}

/// What [`super::vmdisk`] needs from the filesystem's quotas (a seam: the
/// real one needs root and XFS; tests record).
pub trait VmQuota {
    /// Put the file or folder `fd` in project `id`; a folder also passes
    /// it on to what is made in it (`PROJINHERIT`).
    fn set_project(&self, fd: &dyn AsRawFd, id: u32) -> Result<(), String>;
    /// `kind`'s hard block limit for `id`, in bytes; 0 clears it.
    fn set_limit(&self, kind: QuotaKind, id: u32, bytes: u64) -> Result<(), String>;
    /// Bytes `kind`'s `id` holds now.
    fn used(&self, kind: QuotaKind, id: u32) -> Result<u64, String>;
    /// What `kind`'s `id` holds once the volume's deferred frees are
    /// done. XFS frees a deleted file's blocks (and their quota usage) in
    /// the background, and neither `statfs` nor `syncfs` waits for that
    /// (a pool host, kernel 6.8, 12-03: 64 MiB still counted just after the
    /// delete, 0 about 3 ms later), so a non-zero answer is read again for
    /// up to [`SETTLE`].
    fn held(&self, kind: QuotaKind, id: u32) -> Result<u64, String> {
        let end = std::time::Instant::now() + SETTLE;
        loop {
            let n = self.used(kind, id)?;
            if n == 0 || std::time::Instant::now() >= end {
                return Ok(n);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// How long [`VmQuota::held`] waits for deferred frees.
pub const SETTLE: std::time::Duration = std::time::Duration::from_secs(2);

const FS_IOC_FSGETXATTR: libc::c_ulong = 0x801c_581f;
const FS_IOC_FSSETXATTR: libc::c_ulong = 0x401c_5820;
const FS_XFLAG_PROJINHERIT: u32 = 0x0000_0200;

/// `struct fsxattr`.
#[repr(C)]
#[derive(Default)]
struct FsXattr {
    xflags: u32,
    extsize: u32,
    nextents: u32,
    projid: u32,
    cowextsize: u32,
    pad: [u8; 8],
}

/// `struct fs_disk_quota` (linux/dqblk_xfs.h), 112 bytes.
#[repr(C)]
#[derive(Default)]
struct FsDiskQuota {
    version: i8,
    flags: i8,
    fieldmask: u16,
    id: u32,
    blk_hardlimit: u64,
    blk_softlimit: u64,
    ino_hardlimit: u64,
    ino_softlimit: u64,
    bcount: u64,
    icount: u64,
    itimer: i32,
    btimer: i32,
    iwarns: u16,
    bwarns: u16,
    itimer_hi: i8,
    btimer_hi: i8,
    rtbtimer_hi: i8,
    padding2: i8,
    rtb_hardlimit: u64,
    rtb_softlimit: u64,
    rtbcount: u64,
    rtbtimer: i32,
    rtbwarns: u16,
    padding3: i16,
    padding4: [u8; 8],
}

const FS_DQUOT_VERSION: i8 = 1;
const FS_USER_QUOTA: i8 = 1;
const FS_PROJ_QUOTA: i8 = 2;
const FS_DQ_BSOFT: u16 = 1 << 2;
const FS_DQ_BHARD: u16 = 1 << 3;
const USRQUOTA: u32 = 0;
const PRJQUOTA: u32 = 2;
const Q_XGETQUOTA: u32 = (b'X' as u32) << 8 | 3;
const Q_XSETQLIM: u32 = (b'X' as u32) << 8 | 4;
const Q_XGETQSTAT: u32 = (b'X' as u32) << 8 | 5;
/// `quotactl_fd` (Linux 5.14): the same number on x86_64 and aarch64.
#[cfg(target_os = "linux")]
const SYS_QUOTACTL_FD: libc::c_long = 443;

/// `fs_quota_stat.qs_flags`.
pub const FS_QUOTA_UDQ_ACCT: u16 = 0x0001;
pub const FS_QUOTA_UDQ_ENFD: u16 = 0x0002;
pub const FS_QUOTA_PDQ_ACCT: u16 = 0x0010;
pub const FS_QUOTA_PDQ_ENFD: u16 = 0x0020;

fn qcmd(cmd: u32, kind: QuotaKind) -> u32 {
    cmd << 8 | (if kind == QuotaKind::Project { PRJQUOTA } else { USRQUOTA } & 0xff)
}

#[cfg(target_os = "linux")]
fn quotactl_fd(fs: &OwnedFd, cmd: u32, id: u32, addr: *mut libc::c_void) -> std::io::Result<()> {
    // SAFETY: quotactl_fd with a fd we own and a buffer the caller sized
    // for `cmd`.
    let r = unsafe { libc::syscall(SYS_QUOTACTL_FD, fs.as_raw_fd() as libc::c_uint, cmd as libc::c_uint, id as libc::c_int, addr) };
    if r != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Linux only (`quotactl_fd` is a Linux syscall): elsewhere every call
/// fails, so no quota is ever reported as set (fail closed).
#[cfg(not(target_os = "linux"))]
fn quotactl_fd(_fs: &OwnedFd, _cmd: u32, _id: u32, _addr: *mut libc::c_void) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "quotactl_fd is Linux only"))
}

/// The real quotas, through an fd on the data volume.
pub struct FsQuota {
    fs: OwnedFd,
}

impl FsQuota {
    /// An fd on `data_dir` (the folder itself, read-only).
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        use std::os::unix::ffi::OsStrExt;
        let c = std::ffi::CString::new(data_dir.as_os_str().as_bytes()).map_err(|_| "a NUL in data_dir".to_string())?;
        // SAFETY: open with a NUL-terminated path; owned below.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(format!("open {}: {}", data_dir.display(), std::io::Error::last_os_error()));
        }
        // SAFETY: a fresh fd only we hold.
        Ok(FsQuota {
            fs: unsafe { OwnedFd::from_raw_fd(fd) },
        })
    }

    /// `Q_XGETQSTAT`'s flags.
    pub fn stat_flags(&self) -> Result<u16, String> {
        // fs_quota_stat is under 128 bytes; qs_flags is the u16 at 2.
        let mut buf = [0u8; 256];
        quotactl_fd(&self.fs, qcmd(Q_XGETQSTAT, QuotaKind::Project), 0, buf.as_mut_ptr().cast()).map_err(|e| match e.raw_os_error() {
            Some(libc::ENOSYS) => "this kernel has no quotactl_fd (Linux 5.14+)".to_string(),
            _ => format!("Q_XGETQSTAT: {e}"),
        })?;
        Ok(u16::from_ne_bytes([buf[2], buf[3]]))
    }
}

impl VmQuota for FsQuota {
    fn set_project(&self, fd: &dyn AsRawFd, id: u32) -> Result<(), String> {
        let mut x = FsXattr::default();
        // SAFETY: the ioctl fills a struct fsxattr we own.
        if unsafe { libc::ioctl(fd.as_raw_fd(), FS_IOC_FSGETXATTR as _, &mut x as *mut FsXattr) } != 0 {
            return Err(format!("FS_IOC_FSGETXATTR: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: fstat into a zeroed stat we own.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
            return Err(format!("fstat: {}", std::io::Error::last_os_error()));
        }
        x.projid = id;
        if st.st_mode & libc::S_IFMT == libc::S_IFDIR && id != 0 {
            x.xflags |= FS_XFLAG_PROJINHERIT;
        } else if st.st_mode & libc::S_IFMT == libc::S_IFDIR {
            x.xflags &= !FS_XFLAG_PROJINHERIT;
        }
        // SAFETY: the ioctl reads a struct fsxattr we own.
        if unsafe { libc::ioctl(fd.as_raw_fd(), FS_IOC_FSSETXATTR as _, &x as *const FsXattr) } != 0 {
            return Err(format!("FS_IOC_FSSETXATTR projid {id}: {}", std::io::Error::last_os_error()));
        }
        Ok(())
    }

    fn set_limit(&self, kind: QuotaKind, id: u32, bytes: u64) -> Result<(), String> {
        let bb = bytes.div_ceil(512);
        let mut q = FsDiskQuota {
            version: FS_DQUOT_VERSION,
            flags: if kind == QuotaKind::Project { FS_PROJ_QUOTA } else { FS_USER_QUOTA },
            fieldmask: FS_DQ_BHARD | FS_DQ_BSOFT,
            id,
            blk_hardlimit: bb,
            blk_softlimit: bb,
            ..Default::default()
        };
        quotactl_fd(&self.fs, qcmd(Q_XSETQLIM, kind), id, (&mut q as *mut FsDiskQuota).cast()).map_err(|e| format!("set the {kind:?} limit for {id}: {e}"))
    }

    fn used(&self, kind: QuotaKind, id: u32) -> Result<u64, String> {
        let mut q = FsDiskQuota::default();
        match quotactl_fd(&self.fs, qcmd(Q_XGETQUOTA, kind), id, (&mut q as *mut FsDiskQuota).cast()) {
            Ok(()) => Ok(q.bcount * 512),
            // No dquot yet: nothing held.
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(0),
            Err(e) => Err(format!("read the {kind:?} usage of {id}: {e}")),
        }
    }
}

/// The project id of the file or folder `fd`.
pub fn project_of(fd: &dyn AsRawFd) -> Result<u32, String> {
    let mut x = FsXattr::default();
    // SAFETY: the ioctl fills a struct fsxattr we own.
    if unsafe { libc::ioctl(fd.as_raw_fd(), FS_IOC_FSGETXATTR as _, &mut x as *mut FsXattr) } != 0 {
        return Err(format!("FS_IOC_FSGETXATTR: {}", std::io::Error::last_os_error()));
    }
    Ok(x.projid)
}

/// The quotas when the data volume can't be opened: every call fails, so
/// a start is refused before any file and a release keeps its lease.
pub struct NoQuota(pub String);

impl VmQuota for NoQuota {
    fn set_project(&self, _fd: &dyn AsRawFd, _id: u32) -> Result<(), String> {
        Err(self.0.clone())
    }
    fn set_limit(&self, _kind: QuotaKind, _id: u32, _bytes: u64) -> Result<(), String> {
        Err(self.0.clone())
    }
    fn used(&self, _kind: QuotaKind, _id: u32) -> Result<u64, String> {
        Err(self.0.clone())
    }
}

/// `/proc/self/mountinfo`'s line for mount `id`: its filesystem type and
/// super options.
pub fn mount_of(mountinfo: &str, id: u64) -> Option<(String, String)> {
    mountinfo.lines().find_map(|l| {
        let (head, tail) = l.split_once(" - ")?;
        (head.split(' ').next()?.parse::<u64>().ok()? == id).then_some(())?;
        let mut t = tail.split(' ');
        let fstype = t.next()?.to_string();
        let _source = t.next()?;
        Some((fstype, t.next().unwrap_or("").to_string()))
    })
}

/// What Ready and Release say when `data_dir` isn't on the quota'd XFS.
pub const NOT_MOUNTED: &str = "VM data volume not mounted";

/// The data volume's live mount allows both quotas: XFS, `prjquota` and
/// `usrquota` (the kernel's spellings; `pquota`/`uquota` accepted), not
/// the accounting-only `*noenforce` forms.
pub fn mount_opts_ok(fstype: &str, opts: &str) -> Result<(), String> {
    if fstype != "xfs" {
        return Err(format!("{NOT_MOUNTED}: the data folder is on {fstype}, not the quota'd XFS"));
    }
    let has = |names: &[&str]| opts.split(',').any(|o| names.contains(&o));
    let mut missing = Vec::new();
    if !has(&["prjquota", "pquota"]) {
        missing.push("prjquota");
    }
    if !has(&["usrquota", "uquota", "quota"]) {
        missing.push("usrquota");
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("the data volume is not mounted with {} (enforced)", missing.join(" and ")))
    }
}

/// `Q_XGETQSTAT` says accounting and enforcement are on for projects and
/// users.
pub fn stat_ok(flags: u16) -> Result<(), String> {
    let mut off = Vec::new();
    for (bit, what) in [
        (FS_QUOTA_PDQ_ACCT, "project accounting"),
        (FS_QUOTA_PDQ_ENFD, "project enforcement"),
        (FS_QUOTA_UDQ_ACCT, "user accounting"),
        (FS_QUOTA_UDQ_ENFD, "user enforcement"),
    ] {
        if flags & bit == 0 {
            off.push(what);
        }
    }
    if off.is_empty() {
        Ok(())
    } else {
        Err(format!("the kernel reports {} off on the data volume", off.join(", ")))
    }
}

/// Ready's quota check, from the live mount (see the module doc).
#[cfg(target_os = "linux")]
pub fn mount_ready(data_dir: &Path) -> Result<(), String> {
    if !data_dir.is_dir() {
        return Err(format!("{NOT_MOUNTED}: {} is not there", data_dir.display()));
    }
    let q = FsQuota::open(data_dir)?;
    // SAFETY: statx into a zeroed struct we own, on our fd.
    let mut sx: libc::statx = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::statx(q.fs.as_raw_fd(), c"".as_ptr(), libc::AT_EMPTY_PATH, libc::STATX_MNT_ID, &mut sx) };
    if r != 0 || sx.stx_mask & libc::STATX_MNT_ID == 0 {
        return Err(format!("statx {}: no mount id", data_dir.display()));
    }
    let info = std::fs::read_to_string("/proc/self/mountinfo").map_err(|e| format!("/proc/self/mountinfo: {e}"))?;
    let (fstype, opts) = mount_of(&info, sx.stx_mnt_id).ok_or_else(|| format!("{} is on no mount in mountinfo", data_dir.display()))?;
    mount_opts_ok(&fstype, &opts)?;
    stat_ok(q.stat_flags()?)
}

#[cfg(not(target_os = "linux"))]
pub fn mount_ready(_data_dir: &Path) -> Result<(), String> {
    Err("per-VM quotas are Linux (XFS) only".into())
}

#[cfg(test)]
pub mod testing {
    //! A recording [`VmQuota`] for tests.
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[derive(Default)]
    pub struct Recorded {
        /// (inode, project) for each `set_project`.
        pub projects: RefCell<Vec<(u64, u32)>>,
        pub limits: RefCell<Vec<(QuotaKind, u32, u64)>>,
        /// Usage to report (else 0).
        pub usage: RefCell<BTreeMap<(u8, u32), u64>>,
        /// `set_project` fails (a filesystem without projects).
        pub fail_project: bool,
    }

    fn k(kind: QuotaKind) -> u8 {
        kind as u8
    }

    impl Recorded {
        pub fn set_usage(&self, kind: QuotaKind, id: u32, bytes: u64) {
            self.usage.borrow_mut().insert((k(kind), id), bytes);
        }
        /// The last project set on inode `ino`.
        pub fn project_of(&self, ino: u64) -> Option<u32> {
            self.projects.borrow().iter().rev().find(|(i, _)| *i == ino).map(|(_, p)| *p)
        }
        /// The last limit set for (`kind`, `id`).
        pub fn limit_of(&self, kind: QuotaKind, id: u32) -> Option<u64> {
            self.limits.borrow().iter().rev().find(|(kk, i, _)| *kk == kind && *i == id).map(|(_, _, b)| *b)
        }
    }

    impl VmQuota for Recorded {
        fn set_project(&self, fd: &dyn AsRawFd, id: u32) -> Result<(), String> {
            if self.fail_project {
                return Err("FS_IOC_FSSETXATTR: Operation not supported".into());
            }
            // SAFETY: fstat into a zeroed stat we own.
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            assert_eq!(unsafe { libc::fstat(fd.as_raw_fd(), &mut st) }, 0);
            self.projects.borrow_mut().push((st.st_ino as u64, id));
            Ok(())
        }
        fn set_limit(&self, kind: QuotaKind, id: u32, bytes: u64) -> Result<(), String> {
            self.limits.borrow_mut().push((kind, id, bytes));
            Ok(())
        }
        fn used(&self, kind: QuotaKind, id: u32) -> Result<u64, String> {
            Ok(self.usage.borrow().get(&(k(kind), id)).copied().unwrap_or(0))
        }
        /// No background frees here: no wait.
        fn held(&self, kind: QuotaKind, id: u32) -> Result<u64, String> {
            self.used(kind, id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quota_structs_have_the_kernel_s_sizes() {
        assert_eq!(std::mem::size_of::<FsXattr>(), 28);
        assert_eq!(std::mem::size_of::<FsDiskQuota>(), 112);
        assert_eq!(qcmd(Q_XSETQLIM, QuotaKind::Project), 0x0058_0402);
        assert_eq!(qcmd(Q_XGETQUOTA, QuotaKind::User), 0x0058_0300);
    }

    const INFO: &str = "\
22 1 0:21 / /proc rw,nosuid,nodev,noexec,relatime shared:12 - proc proc rw
29 1 259:2 / / rw,relatime shared:1 - ext4 /dev/md2 rw,errors=remount-ro
612 29 7:0 / /srv/jailer rw,relatime shared:322 - xfs /dev/loop0 rw,attr2,inode64,logbufs=8,logbsize=32k,usrquota,prjquota
613 29 7:1 / /srv/other rw,relatime shared:323 - xfs /dev/loop1 rw,attr2,inode64,uqnoenforce,pqnoenforce
";

    #[test]
    fn ready_reads_the_live_mount() {
        let (t, o) = mount_of(INFO, 612).unwrap();
        mount_opts_ok(&t, &o).unwrap();
        let (t, o) = mount_of(INFO, 29).unwrap();
        assert!(mount_opts_ok(&t, &o).unwrap_err().contains("not the quota'd XFS"));
        // Accounting only: not enough.
        let (t, o) = mount_of(INFO, 613).unwrap();
        let e = mount_opts_ok(&t, &o).unwrap_err();
        assert!(e.contains("prjquota and usrquota"), "{e}");
        assert!(mount_opts_ok("xfs", "rw,prjquota").unwrap_err().contains("usrquota"));
        assert!(mount_opts_ok("xfs", "rw,usrquota").unwrap_err().contains("prjquota"));
        assert!(mount_of(INFO, 7).is_none());
    }

    #[test]
    fn ready_needs_both_quotas_accounted_and_enforced() {
        stat_ok(FS_QUOTA_PDQ_ACCT | FS_QUOTA_PDQ_ENFD | FS_QUOTA_UDQ_ACCT | FS_QUOTA_UDQ_ENFD).unwrap();
        assert!(stat_ok(FS_QUOTA_PDQ_ACCT | FS_QUOTA_PDQ_ENFD)
            .unwrap_err()
            .contains("user accounting, user enforcement"));
        assert!(stat_ok(FS_QUOTA_PDQ_ACCT | FS_QUOTA_UDQ_ACCT | FS_QUOTA_UDQ_ENFD)
            .unwrap_err()
            .contains("project enforcement"));
    }

    /// On the test host: not an XFS with both quotas (compute's volumes
    /// aren't), so not ready, and it says why rather than failing open.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_volume_without_quotas_is_not_ready() {
        let e = mount_ready(&std::env::temp_dir()).unwrap_err();
        assert!(e.contains(NOT_MOUNTED) || e.contains("not mounted with") || e.contains("off on"), "{e}");
    }

    /// Status says it plainly (the Steward, m_Thtmo1WcKw).
    #[test]
    fn a_data_folder_off_the_xfs_says_not_mounted() {
        for fs in ["ext4", "tmpfs", "overlay"] {
            assert!(
                mount_opts_ok(fs, "rw,usrquota,prjquota").unwrap_err().starts_with("VM data volume not mounted"),
                "{fs}"
            );
        }
        let gone = std::env::temp_dir().join(format!("k2-vmq-gone-{}", std::process::id()));
        if cfg!(target_os = "linux") {
            assert!(mount_ready(&gone).unwrap_err().starts_with("VM data volume not mounted"));
        }
    }
}
