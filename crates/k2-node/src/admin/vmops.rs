//! The `microvm` wall's job ops, root side (pool PRD S2; step 8e1):
//! [`JobOp::VmStart`](super::jobs::JobOp::VmStart), `VmStatus`, `VmStop`
//! and `VmRelease`.
//!
//! **One VM lock** ([`start_vm`], the Steward's ruling) is held from the
//! grant check to the VMM unit:
//! 1. [`verify_grant`], then the grant is recorded as used and the record
//!    fsynced, so two starts with one grant never both pass;
//! 2. the ids are leased, with the account caches the VM will hold and
//!    their sizes ([`set_kept`]), and the lease file fsynced, so a crash
//!    after this point is always cleaned up by [`recover_on_start`];
//! 3. the jail is filled ([`vmdisk::prepare`]). A cache another VM holds
//!    is attached as a throwaway copy instead ([K5-5]); deciding that
//!    under the same lock is what keeps two VMs from ever holding one
//!    account cache writable;
//! 4. root listens in the jail for the guest's dial (Firecracker connects
//!    a guest's vsock dial to port [`JOB_PORT`] to `v.sock_<port>` there),
//!    then the VMM unit is started from the plan.
//!
//! A failure after step 2 undoes the jail and releases the lease. The
//! grant stays used: one grant, one VM attempt.
//!
//! **The guest link** (step 8e2, [`run_link`]) runs on its own thread
//! once the VM is up: it waits for the guest's dial (at most
//! [`GUEST_DIAL_SECS`]), takes it only from the VM's own VMM (`SO_PEERCRED`
//! uid and gid), unlinks the listener, and starts the frame worker's unit
//! ([`super::vm::worker_argv`]) with the guest's stream as its stdin and
//! the node's channel (the one fd `VmStart` carries) as its stdout. Any
//! failure stops the VM. A release before the dial cancels it.
//!
//! **Whose VM** (the Steward's binding): the lease records the grant's
//! account and ws_key, and `VmStop` and `VmRelease` must name both, or
//! they are refused before anything is stopped ([`VM_NOT_YOURS`]).
//! `VmStatus` stays key-only: its answer carries no account data.
//!
//! **Release** never blocks: it stops the unit (`--no-block`) and answers
//! "stopping" until the unit is gone and no process runs as the VM's ids;
//! then it deletes the jail, puts the kept caches back in project 0, cuts
//! them back to their attach-time size if they grew, gives them back to
//! root, and clears the VM's two quota limits ([`vmdisk::teardown`]); it
//! releases the lease once the volume shows nothing held by the VM's
//! project or VMM uid (XFS frees deleted blocks in the background). A failure part way keeps the lease, so the next
//! release, or root's next start, does it all again. **At root start**, every unreleased lease whose
//! unit is gone (a root crash, a host reboot, a lost VM) is released the
//! same way, and each cache handed back is logged.
//!
//! Not ready, so every `VmStart` is refused, unless the data volume's live
//! mount has project and user quotas accounted and enforced
//! ([`quota_ready`], step 8e3; [`super::vmquota`]).
//!
//! **Network** (step 8f, [`super::vmnethost`]): a `public` VM's tap, its
//! table and forwarding come up after its jail and before its unit, under
//! the same lock, and a start whose tap name another live VM has is
//! refused. Release takes them down before the jail goes; recovery sweeps
//! VM taps and tables with no live lease. `public` is refused unless Ready
//! offers it.

use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_node_proto::admin::{code, AdminRefusal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::vm::{plan, valid_fresh_key, worker_argv, MicroVmConfig, VerifiedImage, VmNetwork, VmPlan, VmStart, VmUids, JOB_PORT, VM_UNIT_PREFIX};
use super::vmdisk;
use super::vmgrant::{read_used, verify_grant, write_used, JobGrant, USED_FILE};
use super::vmimage::HashMemo;
use super::vmlease::{
    lease, read_leases_checked, release, set_kept, set_owner, worker_unit, write_leases, VmLease, VmLeaseFile, VmProbe, LEASE_FILE, VM_KEY_IN_USE,
};
use super::vmnet::name_taken;
use super::vmnethost::{SystemNet, VmNetHost};
use super::vmquota::{FsQuota, NoQuota, QuotaKind, VmQuota};

pub const VM_NOT_READY: &str = "vm_not_ready";
/// `VmStop`/`VmRelease` named another account or workspace than the VM's.
pub const VM_NOT_YOURS: &str = "vm_not_yours";
/// `VmStop` for a key with no live VM.
pub const VM_UNKNOWN: &str = "vm_unknown";
/// How long the guest has to dial in once the VMM unit is up.
pub const GUEST_DIAL_SECS: u64 = 120;

/// `VmStart`: the node's ask and the pool home's grant for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmStartOp {
    pub start: VmStart,
    pub grant: JobGrant,
}

/// What a start did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmStarted {
    pub unit: String,
    /// Drives copied byte for byte (no reflinks on this filesystem).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copied: Vec<String>,
    /// Caches made empty for the account's first use.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_caches: Vec<String>,
    /// Caches another VM holds: attached as a copy, not saved ([K5-5]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub throwaway: Vec<String>,
}

/// Where a release got to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum VmRelease {
    /// Still going: ask again.
    Stopping { why: String },
    /// The jail is gone, the caches are root's, the lease is released.
    Released {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notes: Vec<String>,
    },
}

fn refuse(c: &str, m: impl Into<String>) -> AdminRefusal {
    AdminRefusal::new(c, m)
}

fn vm_lock() -> &'static Mutex<()> {
    static L: OnceLock<Mutex<()>> = OnceLock::new();
    L.get_or_init(Default::default)
}

fn memo() -> &'static Mutex<HashMemo> {
    static M: OnceLock<Mutex<HashMemo>> = OnceLock::new();
    M.get_or_init(Default::default)
}

/// When this root came up (the used-grant record's fallback, PRD §7.2):
/// set by [`recover_on_start`], or by the first VM op.
fn root_started_at(now: i64) -> i64 {
    static T: OnceLock<i64> = OnceLock::new();
    *T.get_or_init(|| now)
}

/// Can each VM's disks be held to its quotas on `data_dir`? Read from the
/// live mount and the kernel's quota state, never from config (the
/// Steward's ruling): see [`super::vmquota::mount_ready`].
pub fn quota_ready(cfg: &MicroVmConfig) -> Result<(), String> {
    super::vmquota::mount_ready(&cfg.data_dir)
}

/// The oldest util-linux whose `setpriv` root uses for the worker: every
/// flag in [`super::vm::worker_argv`] (`--reuid --regid --groups
/// --inh-caps --bounding-set`) is older than this; a pool host has 2.39.3.
pub const SETPRIV_MIN: (u32, u32) = (2, 32);

/// `setpriv --version` (`setpriv from util-linux 2.39.3`): at least
/// [`SETPRIV_MIN`].
pub fn setpriv_version_ok(out: &str) -> Result<(), String> {
    let line = out.lines().next().unwrap_or("").trim();
    let ver = line
        .strip_prefix("setpriv from util-linux ")
        .ok_or_else(|| format!("{} --version said {line:?}", super::vm::SETPRIV))?;
    let mut it = ver.split(['.', '-']).map(|p| p.parse::<u32>().ok());
    match (it.next().flatten(), it.next().flatten()) {
        (Some(maj), Some(min)) if (maj, min) >= SETPRIV_MIN => Ok(()),
        (Some(_), Some(_)) => Err(format!("util-linux {ver} is older than {}.{}", SETPRIV_MIN.0, SETPRIV_MIN.1)),
        _ => Err(format!("unreadable version {ver:?}")),
    }
}

/// `p` and every folder above it: no symlink, owned by `owner`, not
/// group or other writable. (A folder above that someone else could
/// write would let them swap the file.)
pub fn owned_only_by(p: &Path, owner: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    if !p.is_absolute() {
        return Err(format!("{} is not absolute", p.display()));
    }
    for q in p.ancestors() {
        let m = std::fs::symlink_metadata(q).map_err(|e| format!("{}: {e}", q.display()))?;
        if m.file_type().is_symlink() {
            return Err(format!("{} is a symlink", q.display()));
        }
        if m.uid() != owner {
            return Err(format!("{} is owned by uid {}, not {owner}", q.display(), m.uid()));
        }
        if m.mode() & 0o022 != 0 {
            return Err(format!("{} is group or other writable ({:o})", q.display(), m.mode() & 0o7777));
        }
    }
    Ok(())
}

/// Ready's check of the worker's launcher (the Steward's condition 1):
/// [`super::vm::SETPRIV`] is root's all the way up and new enough. The
/// version is asked once per file identity.
pub fn launcher_ready() -> Result<(), String> {
    launcher_ready_at(Path::new(super::vm::SETPRIV), 0)
}

fn launcher_ready_at(p: &Path, owner: u32) -> Result<(), String> {
    use std::os::unix::fs::MetadataExt;
    owned_only_by(p, owner)?;
    let m = std::fs::symlink_metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    if !m.is_file() {
        return Err(format!("{} is not a file", p.display()));
    }
    let id = (m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
    type Memo = Option<((u64, u64, u64, i64, i64, i64, i64), Result<(), String>)>;
    static MEMO: Mutex<Memo> = Mutex::new(None);
    let mut memo = MEMO.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((seen, r)) = memo.as_ref() {
        if *seen == id {
            return r.clone();
        }
    }
    let mut cmd = std::process::Command::new(p);
    cmd.arg("--version").env_clear().current_dir("/");
    let r = match super::fdpass::spawn_output(&mut cmd) {
        Ok(o) if o.status.success() => setpriv_version_ok(&String::from_utf8_lossy(&o.stdout)),
        Ok(o) => Err(format!("{} --version: {}", p.display(), o.status)),
        Err(e) => Err(format!("{} --version: {e}", p.display())),
    };
    *memo = Some((id, r.clone()));
    r
}

/// What the VM ops run against: root's config and state, the machine.
pub struct VmHost<'a> {
    pub cfg: &'a MicroVmConfig,
    pub state_dir: &'a Path,
    pub probe: &'a dyn VmProbe,
    pub root_started_at: i64,
    /// The ids as used: the lease's own in root; tests map them to their
    /// own uid (an unprivileged test can't hand files to another).
    pub ids: fn(VmUids) -> VmUids,
    /// The installed k2-node, whose `vm-worker` the worker's unit runs.
    pub worker_bin: &'a Path,
    /// The data volume's quotas ([`super::vmquota`]).
    pub quota: &'a dyn VmQuota,
    /// Is `data_dir` the quota'd XFS mount ([`super::vmquota::mount_ready`])?
    /// If not, no start, and Release and recovery touch nothing under it:
    /// no creates, no deletes, no lease changes (the Steward, m_Thtmo1WcKw).
    pub volume: fn(&Path) -> Result<(), String>,
    /// The VMs' network ([`super::vmnethost`]).
    pub net: &'a dyn VmNetHost,
}

/// The listener's name in the jail: Firecracker connects a guest's dial
/// to vsock port P to `<uds_path>_P`, and the plan's `uds_path` is
/// `v.sock`.
pub fn guest_socket_name() -> String {
    format!("v.sock_{JOB_PORT}")
}

/// What the guest link needs once the VM is up ([`run_link`]).
pub struct GuestLink {
    pub key: String,
    pub vm_unit: String,
    pub worker_unit: String,
    /// The uid and gid the dial must come from (the VMM's).
    pub vmm: (u32, u32),
    /// [`super::vm::worker_argv`].
    pub argv: Vec<String>,
    pub listener: UnixListener,
    /// The jail's `root` (`O_PATH`), which the listener is in: unlinked
    /// through it, never by path.
    pub dir: OwnedFd,
    /// The listener's path, for logs and tests.
    pub path: PathBuf,
    /// The node's channel, from `VmStart`.
    pub node: OwnedFd,
}

/// Starts the worker's unit: its argv, the guest's stream (stdin) and the
/// node's channel (stdout).
pub type LaunchFn = fn(&[String], OwnedFd, OwnedFd) -> Result<std::process::Child, String>;
/// Stops units (without waiting).
pub type StopFn = fn(&[String]);

/// Keys whose guest link is still to be made: a release takes its key
/// out, which cancels the wait.
fn pending() -> &'static Mutex<BTreeSet<String>> {
    static P: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

fn pending_has(key: &str) -> bool {
    pending().lock().unwrap_or_else(|e| e.into_inner()).contains(key)
}

fn pending_set(key: &str, on: bool) {
    let mut p = pending().lock().unwrap_or_else(|e| e.into_inner());
    if on {
        p.insert(key.to_string());
    } else {
        p.remove(key);
    }
}

/// Bind the guest's listener in the jail, the VMM's own (0600): before
/// the VMM starts, so no process of the VM's ids exists yet to race it.
/// Fd-relative like [`vmdisk`]: the jail's `root` is opened `O_PATH`
/// without following a link, the socket is bound through
/// `/proc/self/fd/<dir>/` (which also keeps the address short of
/// `sockaddr_un`'s 108 bytes, whatever `data_dir` is), and its owner and
/// mode are set relative to the folder.
#[cfg(target_os = "linux")]
fn bind_guest(jail_root: &Path, uids: VmUids) -> Result<(UnixListener, OwnedFd, PathBuf), String> {
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    let path = jail_root.join(guest_socket_name());
    let c = std::ffi::CString::new(jail_root.as_os_str().as_bytes()).map_err(|_| "a NUL in the jail's path".to_string())?;
    // SAFETY: open with a NUL-terminated path; the fd is owned below.
    let raw = unsafe { libc::open(c.as_ptr(), libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
    if raw < 0 {
        return Err(format!("open {}: {}", jail_root.display(), std::io::Error::last_os_error()));
    }
    // SAFETY: a fresh fd that only we hold.
    let dir = unsafe { OwnedFd::from_raw_fd(raw) };
    let name = std::ffi::CString::new(guest_socket_name()).expect("no NUL");
    let l = UnixListener::bind(format!("/proc/self/fd/{raw}/{}", guest_socket_name())).map_err(|e| format!("listen at {}: {e}", path.display()))?;
    // SAFETY: *at calls on our folder fd with a NUL-terminated name.
    if unsafe { libc::fchownat(raw, name.as_ptr(), uids.vmm, uids.gid, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
        return Err(format!("chown {}: {}", path.display(), std::io::Error::last_os_error()));
    }
    // SAFETY: as above (the socket was just made; nothing of the VM runs yet).
    if unsafe { libc::fchmodat(raw, name.as_ptr(), 0o600, 0) } != 0 {
        return Err(format!("chmod {}: {}", path.display(), std::io::Error::last_os_error()));
    }
    l.set_nonblocking(true).map_err(|e| format!("listener: {e}"))?;
    Ok((l, dir, path))
}

#[cfg(not(target_os = "linux"))]
fn bind_guest(_jail_root: &Path, _uids: VmUids) -> Result<(UnixListener, OwnedFd, PathBuf), String> {
    Err("the guest link is Linux only".into())
}

/// Unlink the guest's listener through the jail's folder fd.
fn unlink_guest(dir: &OwnedFd) {
    let name = std::ffi::CString::new(guest_socket_name()).expect("no NUL");
    // SAFETY: unlinkat on our folder fd with a NUL-terminated name.
    unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) };
}

/// The peer's uid and gid (`SO_PEERCRED`).
fn peer_ids(s: &UnixStream) -> Result<(u32, u32), String> {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: a zeroed ucred we own, filled by getsockopt.
        let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        // SAFETY: a live socket; cred and len are valid out-pointers.
        let rc = unsafe {
            libc::getsockopt(
                s.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                &mut cred as *mut _ as *mut libc::c_void,
                &mut len,
            )
        };
        if rc != 0 {
            return Err(format!("SO_PEERCRED: {}", std::io::Error::last_os_error()));
        }
        Ok((cred.uid, cred.gid))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = s;
        Err("the guest link is Linux only".into())
    }
}

/// Wait for the guest's dial on `l` (non-blocking) for at most `within`,
/// or until `cancelled`. Only a dial from `want` (uid, gid) is taken; any
/// other ends the wait with an error (the caller stops the VM).
pub fn accept_guest(l: &UnixListener, want: (u32, u32), within: Duration, cancelled: &dyn Fn() -> bool) -> Result<UnixStream, String> {
    let end = Instant::now() + within;
    loop {
        if cancelled() {
            return Err("the VM was released".into());
        }
        let now = Instant::now();
        if now >= end {
            return Err(format!("no dial from the guest within {} s", within.as_secs()));
        }
        let slice = (end - now).min(Duration::from_millis(250));
        let mut pfd = libc::pollfd {
            fd: l.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one pollfd we own, for the call.
        let r = unsafe { libc::poll(&mut pfd, 1, slice.as_millis() as libc::c_int) };
        if r < 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("poll: {e}"));
        }
        if r == 0 {
            continue;
        }
        match l.accept() {
            Ok((s, _)) => {
                let got = peer_ids(&s)?;
                if got != want {
                    return Err(format!("a dial from uid {} gid {}, not the VMM's {}:{}", got.0, got.1, want.0, want.1));
                }
                s.set_nonblocking(false).map_err(|e| format!("guest stream: {e}"))?;
                return Ok(s);
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) => {}
            Err(e) => return Err(format!("accept: {e}")),
        }
    }
}

/// The guest link (see the module doc). Blocks until the worker ends, or
/// the link fails (then the VM is stopped). Returns a line to log.
pub fn run_link(link: GuestLink, launch: LaunchFn, stop: StopFn, within: Duration) -> String {
    let GuestLink {
        key,
        vm_unit,
        worker_unit,
        vmm,
        argv,
        listener,
        dir,
        path: _,
        node,
    } = link;
    let r = accept_guest(&listener, vmm, within, &|| !pending_has(&key));
    // The listener goes once the guest has dialled (or won't).
    unlink_guest(&dir);
    drop((listener, dir));
    let units = [vm_unit, worker_unit.clone()];
    let line = match r {
        Err(e) => {
            stop(&units);
            format!("no guest link: {e}; the VM is stopped")
        }
        Ok(conn) => {
            // Under the VM lock: a release in between wins.
            let child = {
                let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
                if pending_has(&key) {
                    launch(&argv, OwnedFd::from(conn), node)
                } else {
                    Err("the VM was released".into())
                }
            };
            match child {
                Err(e) => {
                    stop(&units);
                    format!("frame worker not started: {e}; the VM is stopped")
                }
                Ok(mut c) => match c.wait() {
                    Ok(st) => format!("frame worker {worker_unit} ended: {st}"),
                    Err(e) => format!("frame worker {worker_unit}: wait: {e}"),
                },
            }
        }
    };
    pending_set(&key, false);
    line
}

/// Is `l` the VM of `account` and `ws_key`? A lease from before the
/// binding (both empty) is no one's.
fn owned_by(l: &VmLease, account: &str, ws_key: &str) -> bool {
    !l.account.is_empty() && l.account == account && l.ws_key == ws_key
}

fn not_yours(key: &str) -> AdminRefusal {
    crate::nlog!("admin executor: VM {key}: a stop or release named another account or workspace; refused");
    refuse(VM_NOT_YOURS, "this VM belongs to another account or workspace")
}

impl VmHost<'_> {
    fn jail_base(&self) -> std::path::PathBuf {
        self.cfg.data_dir.join("jail")
    }
}

/// Is the account cache at `p` free to attach (handed back to root:
/// [`vmdisk::handed_back`]), and its size; `None`: another VM holds it,
/// or a release didn't finish. A missing cache starts from the template.
fn cache_free(p: &Path, data_dir: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    match std::fs::symlink_metadata(p) {
        Ok(m) => (m.is_file() && vmdisk::handed_back(&m)).then_some(m.size()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(
            std::fs::metadata(data_dir.join("templates").join(vmdisk::CACHE_TEMPLATE))
                .map(|m| m.size())
                .unwrap_or(0),
        ),
        Err(_) => None,
    }
}

/// Start a VM (see the module doc). `spawn` starts the VMM unit from the
/// plan, and stops it again if it can't. `node` is the node's channel;
/// `link` gets the guest link once the VM is up (it runs [`run_link`] on a
/// thread of its own).
pub fn start_vm(
    h: &VmHost,
    op: &VmStartOp,
    image: &VerifiedImage,
    now: i64,
    spawn: &dyn Fn(&VmPlan) -> Result<(), String>,
    node: OwnedFd,
    link: &dyn Fn(GuestLink),
) -> Result<VmStarted, AdminRefusal> {
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
    // 0. The data volume, before the grant is spent.
    (h.volume)(&h.cfg.data_dir).map_err(|e| refuse(VM_NOT_READY, e))?;
    // 1. The grant: checked, then recorded before anything else happens.
    let used_path = h.state_dir.join(USED_FILE);
    let mut used = read_used(&used_path, h.root_started_at);
    let g = verify_grant(&op.start, &op.grant, &h.cfg.grant_keys, &h.cfg.host, now, &used)?;
    used.record(&op.grant.key, op.grant.expires_at, now);
    write_used(&used_path, &used).map_err(|e| refuse(code::FAILED, format!("record the grant: {e}")))?;
    // 2. The ids, the caches it will hold and their sizes, fsynced.
    let key = g.start().key.clone();
    let lease_path = h.state_dir.join(LEASE_FILE);
    let mut leases = read_leases_checked(&lease_path, &h.jail_base(), h.probe)?;
    if g.start().network == VmNetwork::Public {
        let live = leases.leases.values().filter(|l| !l.released).map(|l| l.key.as_str());
        if let Some(other) = name_taken(&key, live) {
            crate::nlog!("admin executor: VM {key}: its tap name is live VM {other}'s; refused");
            return Err(refuse(VM_KEY_IN_USE, "another live VM has this VM's tap and table name"));
        }
    }
    let (index, uids) = lease(&mut leases, &h.cfg.ids, &h.jail_base(), &key, now, h.probe)?;
    let uids = (h.ids)(uids);
    let mut p = plan(&g, h.cfg, image, uids)?;
    let (mut kept, mut throwaway) = (Vec::new(), Vec::new());
    for d in p.disks.iter_mut().filter(|d| d.keep) {
        match cache_free(&d.source, &h.cfg.data_dir) {
            Some(size) => kept.push((d.source.clone(), size)),
            None => {
                d.keep = false;
                throwaway.push(d.drive_id.clone());
            }
        }
    }
    set_kept(&mut leases, &key, kept.clone());
    set_owner(&mut leases, &key, &g.start().account, &g.start().ws_key);
    write_leases(&lease_path, &leases).map_err(|e| refuse(code::FAILED, format!("record the lease: {e}")))?;
    // 3, 4. The jail, the network, the guest's listener, then the unit;
    // undone on any failure.
    let public = p.tap.is_some();
    let r = serde_json::to_vec_pretty(&p.vm_config)
        .map_err(|e| refuse(code::FAILED, format!("vm.json: {e}")))
        .and_then(|vm_json| vmdisk::prepare(&h.cfg.data_dir, &p, image, uids, &vm_json, h.quota))
        .and_then(|prep| {
            if public {
                h.net
                    .up(&key, index, uids)
                    .map_err(|e| refuse(code::FAILED, format!("the VM's network: {e}")))?;
            }
            Ok(prep)
        })
        .and_then(|prep| bind_guest(&p.jail_root, uids).map(|l| (prep, l)).map_err(|e| refuse(code::FAILED, e)))
        .and_then(|(prep, l)| {
            spawn(&p)
                .map(|()| (prep, l))
                .map_err(|e| refuse(code::FAILED, format!("start {}: {e}", p.unit)))
        });
    match r {
        Ok((prep, (listener, dir, path))) => {
            pending_set(&key, true);
            link(GuestLink {
                key: key.clone(),
                vm_unit: p.unit.clone(),
                worker_unit: worker_unit(&key),
                vmm: (uids.vmm, uids.gid),
                argv: worker_argv(&key, uids, p.runtime_secs, h.worker_bin, &h.cfg.data_dir),
                listener,
                dir,
                path,
                node,
            });
            Ok(VmStarted {
                unit: p.unit,
                copied: prep.copied,
                new_caches: prep.new_caches,
                throwaway,
            })
        }
        Err(e) => {
            if let Err(t) = vmdisk::teardown(&h.cfg.data_dir, &key, &kept, uids, h.quota) {
                crate::nlog!("admin executor: VM {key}: undo after a failed start: {t}");
            }
            if public {
                if let Err(d) = h.net.down(&key) {
                    // Its tap or table may be left: the lease stays, so a
                    // release or root's next start takes them down.
                    crate::nlog!("admin executor: VM {key}: undo its network after a failed start: {d}; the lease stays");
                    return Err(e);
                }
            }
            release(&mut leases, &key);
            if let Err(w) = write_leases(&lease_path, &leases) {
                crate::nlog!("admin executor: VM {key}: release the lease after a failed start: {w}");
            }
            Err(e)
        }
    }
}

/// Release `key`'s VM once its unit and processes are gone (under the VM
/// lock; the caller writes the lease file).
fn release_locked(h: &VmHost, leases: &mut VmLeaseFile, key: &str) -> Result<VmRelease, AdminRefusal> {
    // Another live VM with this VM's tap name (a hash clash; that start was
    // refused, but a `none` VM may share it): its network is not ours to
    // take down.
    let shared = name_taken(key, leases.leases.values().filter(|o| !o.released).map(|o| o.key.as_str())).is_some();
    let Some((i, l)) = leases.live(key) else {
        return Ok(VmRelease::Released { notes: vec![] });
    };
    if let Err(e) = (h.volume)(&h.cfg.data_dir) {
        return Ok(VmRelease::Stopping {
            why: format!("{e}; nothing under it is touched until it is"),
        });
    }
    for unit in [l.unit.clone(), worker_unit(key)] {
        if h.probe.unit_live(&unit) {
            return Ok(VmRelease::Stopping {
                why: format!("{unit} is still loaded"),
            });
        }
    }
    let ids = (h.ids)(h.cfg.ids.ids(i));
    for uid in [ids.vmm, ids.worker] {
        for p in h.probe.pids(uid) {
            h.probe.kill(p, uid);
        }
        let left = h.probe.pids(uid);
        if !left.is_empty() {
            return Ok(VmRelease::Stopping {
                why: format!("uid {uid} still runs {left:?}"),
            });
        }
    }
    if !shared {
        h.net.down(key).map_err(|e| refuse(code::FAILED, format!("the VM's network: {e}")))?;
    }
    let notes = vmdisk::teardown(&h.cfg.data_dir, key, &l.kept_sized(), ids, h.quota).map_err(|e| refuse(code::FAILED, e))?;
    // The volume frees deleted blocks in the background (see
    // VmQuota::held): the ids stay leased until it has. Never cleared
    // early: a VM's file left somewhere else keeps them held, and says so.
    let mut held = Vec::new();
    for (kind, id) in [(QuotaKind::Project, ids.gid), (QuotaKind::User, ids.vmm)] {
        let n = h.quota.used(kind, id).map_err(|e| refuse(code::FAILED, e))?;
        if n != 0 {
            held.push(format!("{} {id} holds {n} bytes", if kind == QuotaKind::Project { "project" } else { "uid" }));
        }
    }
    if !held.is_empty() {
        let held = held.join(", ");
        let (secs, loud) = note_freeing(key, &held, Instant::now());
        if let Some(line) = loud {
            crate::nlog!("admin executor: {line}");
        }
        return Ok(VmRelease::Stopping {
            why: format!("the data volume still shows {held} ({secs} s after the teardown)"),
        });
    }
    freeing_done(key);
    release(leases, key);
    Ok(VmRelease::Released { notes })
}

/// How long a torn-down VM's ids may still hold blocks before root says
/// so loudly (once): longer than any deferred free, so something of the
/// VM's was left outside its jail.
pub const FREEING_LOUD_SECS: u64 = 60;

/// Keys whose ids still held blocks after their teardown: since when, and
/// whether that was logged loudly.
fn freeing() -> &'static Mutex<std::collections::BTreeMap<String, (Instant, bool)>> {
    static F: OnceLock<Mutex<std::collections::BTreeMap<String, (Instant, bool)>>> = OnceLock::new();
    F.get_or_init(Default::default)
}

/// `key`'s ids still hold `held` at `now`: seconds since that was first
/// seen, and the loud line, once, past [`FREEING_LOUD_SECS`].
fn note_freeing(key: &str, held: &str, now: Instant) -> (u64, Option<String>) {
    let mut f = freeing().lock().unwrap_or_else(|e| e.into_inner());
    let (since, logged) = f.entry(key.to_string()).or_insert((now, false));
    let secs = now.saturating_duration_since(*since).as_secs();
    if secs < FREEING_LOUD_SECS || *logged {
        return (secs, None);
    }
    *logged = true;
    (
        secs,
        Some(format!(
            "VM {key}: LEFTOVER: {secs} s after its teardown the data volume still shows {held}; \
             its ids stay leased until that is gone (a file of the VM's outside its jail?)"
        )),
    )
}

fn freeing_done(key: &str) {
    freeing().lock().unwrap_or_else(|e| e.into_inner()).remove(key);
}

/// The VM's two units.
fn units_of(key: &str) -> [String; 2] {
    [format!("{VM_UNIT_PREFIX}{key}.service"), worker_unit(key)]
}

/// `VmStop`: the VM's units are told to stop, if it is `account`'s and
/// `ws_key`'s. Returns the VM's unit.
pub fn stop_vm(h: &VmHost, key: &str, account: &str, ws_key: &str, stop: &dyn Fn(&[String])) -> Result<String, AdminRefusal> {
    if !valid_fresh_key(key) {
        return Err(refuse(code::BAD_ARGS, "not a VM job key"));
    }
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
    let leases = read_leases_checked(&h.state_dir.join(LEASE_FILE), &h.jail_base(), h.probe)?;
    let Some((_, l)) = leases.live(key) else {
        return Err(refuse(VM_UNKNOWN, "no VM runs with this key"));
    };
    if !owned_by(l, account, ws_key) {
        return Err(not_yours(key));
    }
    let units = units_of(key);
    stop(&units);
    Ok(units[0].clone())
}

/// `VmRelease`: stop the VM's units, then release it once they are gone
/// (see the module doc), if it is `account`'s and `ws_key`'s. A key with
/// no live VM is released already.
pub fn release_vm(h: &VmHost, key: &str, account: &str, ws_key: &str, stop: &dyn Fn(&[String])) -> Result<VmRelease, AdminRefusal> {
    if !valid_fresh_key(key) {
        return Err(refuse(code::BAD_ARGS, "not a VM job key"));
    }
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
    let lease_path = h.state_dir.join(LEASE_FILE);
    let mut leases = read_leases_checked(&lease_path, &h.jail_base(), h.probe)?;
    match leases.live(key) {
        None => return Ok(VmRelease::Released { notes: vec![] }),
        Some((_, l)) if !owned_by(l, account, ws_key) => return Err(not_yours(key)),
        Some(_) => {}
    }
    // A guest link still waiting for the dial gives up.
    pending_set(key, false);
    stop(&units_of(key));
    let r = release_locked(h, &mut leases, key)?;
    if matches!(r, VmRelease::Released { .. }) {
        write_leases(&lease_path, &leases).map_err(|e| refuse(code::FAILED, format!("record the release: {e}")))?;
    }
    Ok(r)
}

/// A recovery skipped because the data volume wasn't mounted: run by the
/// next VM op once it is ([`recover_if_waiting`]).
fn recovery_waits() -> &'static Mutex<BTreeSet<PathBuf>> {
    static W: OnceLock<Mutex<BTreeSet<PathBuf>>> = OnceLock::new();
    W.get_or_init(Default::default)
}

fn set_recovery_waits(data_dir: &Path, on: bool) {
    let mut w = recovery_waits().lock().unwrap_or_else(|e| e.into_inner());
    if on {
        w.insert(data_dir.to_path_buf());
    } else {
        w.remove(data_dir);
    }
}

/// Does a recovery wait for `data_dir`'s volume?
pub fn recovery_waiting(data_dir: &Path) -> bool {
    recovery_waits().lock().unwrap_or_else(|e| e.into_inner()).contains(data_dir)
}

/// How often root looks again for a data volume a held-back recovery
/// waits for.
pub const VOLUME_WATCH_SECS: u64 = 60;

/// Every `every`, `tick` (it runs a held-back recovery if the volume is
/// there, and says whether one still waits) until nothing waits: a quiet
/// box keeps no stale leases (the Steward, m_yySxvlBzvs).
pub fn watch_volume(every: Duration, mut tick: impl FnMut() -> bool) {
    loop {
        std::thread::sleep(every);
        if !tick() {
            return;
        }
    }
}

/// Run the recovery a missing data volume held back, if it's there now.
pub fn recover_if_waiting(h: &VmHost) -> Vec<String> {
    let waits = recovery_waits().lock().unwrap_or_else(|e| e.into_inner()).contains(&h.cfg.data_dir);
    if !waits || (h.volume)(&h.cfg.data_dir).is_err() {
        return vec![];
    }
    recover(h)
}

/// At root start: release every lease whose VM is gone. Lines to log.
pub fn recover(h: &VmHost) -> Vec<String> {
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
    if let Err(e) = (h.volume)(&h.cfg.data_dir) {
        set_recovery_waits(&h.cfg.data_dir, true);
        return vec![format!("{e}: recovery waits; nothing under {} is touched", h.cfg.data_dir.display())];
    }
    set_recovery_waits(&h.cfg.data_dir, false);
    let lease_path = h.state_dir.join(LEASE_FILE);
    let mut leases = match read_leases_checked(&lease_path, &h.jail_base(), h.probe) {
        Ok(l) => l,
        Err(e) => return vec![format!("VM leases: {e}")],
    };
    let left: Vec<String> = leases.leases.values().filter(|l| !l.released).map(|l| l.key.clone()).collect();
    let mut out = Vec::new();
    for key in left {
        match release_locked(h, &mut leases, &key) {
            Ok(VmRelease::Released { notes }) => {
                out.push(format!("VM {key}: left over from before this start; released"));
                out.extend(notes.into_iter().map(|n| format!("VM {key}: {n}")));
            }
            Ok(VmRelease::Stopping { why }) => out.push(format!("VM {key}: still running ({why}); left to its release")),
            Err(e) => out.push(format!("VM {key}: release at start failed: {e}")),
        }
    }
    if let Err(e) = write_leases(&lease_path, &leases) {
        out.push(format!("VM leases: {e}"));
    }
    let live: Vec<String> = leases.leases.values().filter(|l| !l.released).map(|l| l.key.clone()).collect();
    out.extend(h.net.sweep(&live));
    out
}

/// A lease younger than this is a VM still starting: root's sweep leaves
/// it alone whatever its units say (a start holds the VM lock until its
/// unit is up; this is the margin on top).
pub const SWEEP_START_GRACE_SECS: i64 = 300;
/// How often root's sweep looks.
pub const SWEEP_SECS: u64 = 60;

/// Root's timer (the node-restart gap): release every lease whose VM root
/// itself sees has ended, that is, both its units read as not loaded. No
/// input from the node: a node that restarted has no record of its VMs,
/// and one that never comes back never asks. Left alone, each with a line
/// when it isn't plainly running:
/// - a lease younger than [`SWEEP_START_GRACE_SECS`] (still starting);
/// - a unit that is loaded (running);
/// - a unit whose state root can't read (logged);
/// - a release that fails or can't finish yet (the lease stays; logged).
///
/// The same release as [`release_vm`] and [`recover`], under the VM lock.
/// Nothing under the data volume is touched while it isn't mounted.
pub fn sweep(h: &VmHost, now: i64) -> Vec<String> {
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
    if (h.volume)(&h.cfg.data_dir).is_err() {
        return vec![];
    }
    let lease_path = h.state_dir.join(LEASE_FILE);
    let mut leases = match read_leases_checked(&lease_path, &h.jail_base(), h.probe) {
        Ok(l) => l,
        Err(e) => return vec![format!("VM sweep: leases: {e}")],
    };
    let left: Vec<(String, String, i64)> = leases.leases.values().filter(|l| !l.released).map(|l| (l.key.clone(), l.unit.clone(), l.leased_at)).collect();
    let mut out = Vec::new();
    let mut released = false;
    'each: for (key, unit, leased_at) in left {
        if now < leased_at.saturating_add(SWEEP_START_GRACE_SECS) {
            continue;
        }
        for u in [unit, worker_unit(&key)] {
            match h.probe.unit_state(&u) {
                Ok(true) => continue 'each,
                Ok(false) => {}
                Err(e) => {
                    out.push(format!("VM {key}: the sweep can't read {u}'s state ({e}); left alone"));
                    continue 'each;
                }
            }
        }
        match release_locked(h, &mut leases, &key) {
            Ok(VmRelease::Released { notes }) => {
                released = true;
                out.push(format!("VM {key}: its units ended; released by the sweep"));
                out.extend(notes.into_iter().map(|n| format!("VM {key}: {n}")));
            }
            Ok(VmRelease::Stopping { why }) => out.push(format!("VM {key}: its units ended, not released yet ({why}); the lease stays")),
            Err(e) => out.push(format!("VM {key}: the sweep's release failed ({e}); the lease stays")),
        }
    }
    if released {
        if let Err(e) = write_leases(&lease_path, &leases) {
            out.push(format!("VM sweep: record the releases: {e}"));
        }
    }
    out
}

/// Root's sweep thread: [`sweep`] every [`SWEEP_SECS`], logging a line
/// only when it is new (a unit root can't read says so once, not every
/// minute, until something changes).
fn spawn_sweep(e: &super::exec::Executor) {
    let e = e.bg_handle();
    let spawned = std::thread::Builder::new().name("k2vm-sweep".into()).spawn(move || {
        let mut last = BTreeSet::new();
        loop {
            std::thread::sleep(Duration::from_secs(SWEEP_SECS));
            let Ok(cfg) = e.microvm_cfg() else { continue };
            let now = e.now();
            let lines: BTreeSet<String> = e.with_vm_host(&cfg, |h| sweep(h, now)).into_iter().collect();
            for line in lines.difference(&last) {
                crate::nlog!("admin executor: {line}");
            }
            last = lines;
        }
    });
    if let Err(err) = spawned {
        crate::nlog!("admin executor: VM sweep: {err}");
    }
}

/// The network watch's tick: reload lost tables (forwarding off first),
/// re-render on address changes ([`super::vmnethost::refresh`]).
pub fn refresh_net(h: &VmHost, net: &SystemNet) -> Vec<String> {
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
    let leases = match read_leases_checked(&h.state_dir.join(LEASE_FILE), &h.jail_base(), h.probe) {
        Ok(l) => l,
        // Blind: close everything until the leases can be read.
        Err(e) => return super::vmnethost::close_all(&net.state_dir, net.plan.as_ref().map(|p| p.uplink.as_str()), &format!("the VM leases: {e}")),
    };
    let live: Vec<(String, u32)> = leases.leases.iter().filter(|(_, l)| !l.released).map(|(i, l)| (l.key.clone(), *i)).collect();
    super::vmnethost::refresh(net, &live)
}

fn unit_of(key: &str) -> Result<String, AdminRefusal> {
    if !valid_fresh_key(key) {
        return Err(refuse(code::BAD_ARGS, "not a VM job key"));
    }
    Ok(format!("{VM_UNIT_PREFIX}{key}.service"))
}

fn systemd_run() -> Result<&'static str, String> {
    ["/usr/bin/systemd-run", "/bin/systemd-run"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .ok_or_else(|| "systemd-run not found".to_string())
}

/// Start the worker's unit: [`super::vm::worker_argv`], with the guest's
/// stream as stdin, the node's channel as stdout, and root's stderr (the
/// journal). `--pipe` keeps systemd-run running until the worker ends.
fn launch_worker(argv: &[String], guest: OwnedFd, node: OwnedFd) -> Result<std::process::Child, String> {
    let mut cmd = std::process::Command::new(systemd_run()?);
    cmd.args(&argv[1..])
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .current_dir("/")
        .stdin(std::process::Stdio::from(guest))
        .stdout(std::process::Stdio::from(node))
        .stderr(std::process::Stdio::inherit());
    let _g = super::fdpass::spawn_guard();
    cmd.spawn().map_err(|e| format!("systemd-run: {e}"))
}

/// Tell units to stop, without waiting.
fn stop_units(units: &[String]) {
    for u in units {
        let _ = super::jobs::systemctl(&["stop", "--no-block", u]);
        let _ = super::jobs::systemctl(&["reset-failed", u]);
    }
}

/// Run the guest link on a thread of its own; if there can't be one, the
/// VM stops.
fn spawn_link(link: GuestLink) {
    let key = link.key.clone();
    let units = units_of(&key);
    let r = std::thread::Builder::new().name("k2-vm-link".into()).spawn(move || {
        let key = link.key.clone();
        let line = run_link(link, launch_worker, stop_units, Duration::from_secs(GUEST_DIAL_SECS));
        crate::nlog!("admin executor: VM {key}: {line}");
    });
    if let Err(e) = r {
        crate::nlog!("admin executor: VM {key}: no guest link thread ({e}); stopping it");
        pending_set(&key, false);
        stop_units(&units);
    }
}

/// `VmStart`'s fds: exactly one, a socket (the node's channel).
fn node_channel(mut fds: Vec<OwnedFd>) -> Result<OwnedFd, AdminRefusal> {
    let bad = || refuse(code::MALFORMED, "a VM start carries the node's channel: exactly one socket");
    if fds.len() != 1 {
        return Err(bad());
    }
    let fd = fds.pop().expect("one");
    // SAFETY: fstat into a zeroed stat we own, on a fd we own.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 || (st.st_mode & libc::S_IFMT) != libc::S_IFSOCK {
        return Err(bad());
    }
    Ok(fd)
}

/// Start the VMM unit: the plan's own systemd-run argv, nothing else.
fn spawn_vm_unit(p: &VmPlan) -> Result<(), String> {
    let prog = systemd_run()?;
    let out = std::process::Command::new(prog)
        .args(&p.argv[1..])
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("systemd-run: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let _ = super::jobs::systemctl(&["stop", &p.unit]);
    let _ = super::jobs::systemctl(&["reset-failed", &p.unit]);
    Err(format!("systemd-run: {}", String::from_utf8_lossy(&out.stderr).trim()))
}

impl super::exec::Executor {
    fn microvm_cfg(&self) -> Result<MicroVmConfig, AdminRefusal> {
        if !cfg!(target_os = "linux") {
            return Err(refuse(code::NOT_CONFIGURED, "the microvm wall is Linux only"));
        }
        super::jobs::read_jobs_file(&self.paths.config_dir)
            .map_err(|e| refuse(code::NOT_CONFIGURED, e))?
            .and_then(|f| f.microvm)
            .ok_or_else(|| refuse(code::NOT_CONFIGURED, "no [microvm] in jobs.toml"))
    }

    /// The VMs' network on this machine, from `[microvm.net]` if it is valid.
    fn system_net(&self, cfg: &MicroVmConfig) -> SystemNet {
        SystemNet {
            plan: cfg.net.as_ref().and_then(|n| n.check(cfg.ids.slots).ok()),
            state_dir: self.paths.state_dir.clone(),
            link: super::vmnethost::tap_argvs,
        }
    }

    /// The VMs' network with no usable config: it can still close.
    fn system_net_none(&self) -> SystemNet {
        SystemNet {
            plan: None,
            state_dir: self.paths.state_dir.clone(),
            link: super::vmnethost::tap_argvs,
        }
    }

    /// May VMs here get `public` now?
    pub(crate) fn vm_net_ready(&self, cfg: &MicroVmConfig) -> Result<(), String> {
        if !cfg!(target_os = "linux") {
            return Err("Linux only".into());
        }
        super::vmnethost::net_ready(cfg.net.as_ref(), cfg.ids.slots, &super::vmnethost::facts_now()).map(|_| ())
    }

    fn with_vm_host<T>(&self, cfg: &MicroVmConfig, f: impl FnOnce(&VmHost) -> T) -> T {
        let net = self.system_net(cfg);
        let fs;
        let none;
        let quota: &dyn VmQuota = match FsQuota::open(&cfg.data_dir) {
            Ok(q) => {
                fs = q;
                &fs
            }
            Err(e) => {
                none = NoQuota(e);
                &none
            }
        };
        let h = VmHost {
            cfg,
            state_dir: &self.paths.state_dir,
            probe: &super::vmlease::SystemVmProbe,
            root_started_at: root_started_at(self.now()),
            ids: |u| u,
            worker_bin: &self.paths.binary,
            quota,
            volume: super::vmquota::mount_ready,
            net: &net,
        };
        for line in recover_if_waiting(&h) {
            crate::nlog!("admin executor: {line}");
        }
        f(&h)
    }

    /// `VmStart`: only when Ready would say ready. `fds` is what came with
    /// it: the node's channel, exactly.
    pub(crate) fn vm_start(&self, op: &VmStartOp, fds: Vec<OwnedFd>) -> Result<VmStarted, AdminRefusal> {
        let node = node_channel(fds)?;
        let cfg = self.microvm_cfg()?;
        let ready = self.microvm_ready().ok_or_else(|| refuse(code::NOT_CONFIGURED, "no [microvm] in jobs.toml"))?;
        if !ready.ready {
            return Err(refuse(VM_NOT_READY, ready.why.unwrap_or_default()));
        }
        if op.start.network == VmNetwork::Public && !ready.networks.contains(&VmNetwork::Public) {
            return Err(refuse(VM_NOT_READY, format!("network public: {}", ready.net_why.unwrap_or_default())));
        }
        // Hashing a new image can take a while: outside the VM lock.
        let image = {
            let mut m = memo().lock().unwrap_or_else(|e| e.into_inner());
            super::vmimage::verify_image(&cfg.data_dir, &op.start.image, &cfg.image_keys, &cfg.grant_keys, &mut m)?
        };
        let now = self.now();
        let r = self.with_vm_host(&cfg, |h| start_vm(h, op, &image, now, &spawn_vm_unit, node, &spawn_link));
        match &r {
            Ok(s) => crate::nlog!("admin executor: VM {} started ({})", op.start.key, s.unit),
            Err(e) => crate::nlog!("admin executor: VM {} refused: {e}", op.start.key),
        }
        r
    }

    pub(crate) fn vm_status(&self, key: &str) -> Result<super::jobs::UnitStatus, AdminRefusal> {
        self.microvm_cfg()?;
        super::jobs::unit_status(&unit_of(key)?).map_err(|e| refuse(code::FAILED, e))
    }

    /// `VmStop`: only the VM's own account and workspace.
    pub(crate) fn vm_stop(&self, key: &str, account: &str, ws_key: &str) -> Result<Value, AdminRefusal> {
        let cfg = self.microvm_cfg()?;
        let unit = self.with_vm_host(&cfg, |h| stop_vm(h, key, account, ws_key, &|u: &[String]| stop_units(u)))?;
        Ok(json!({ "stopping": unit }))
    }

    /// `VmRelease`: never blocks (see the module doc); only the VM's own
    /// account and workspace.
    pub(crate) fn vm_release(&self, key: &str, account: &str, ws_key: &str) -> Result<VmRelease, AdminRefusal> {
        let cfg = self.microvm_cfg()?;
        let r = self.with_vm_host(&cfg, |h| release_vm(h, key, account, ws_key, &|u: &[String]| stop_units(u)))?;
        if let VmRelease::Released { notes } = &r {
            for n in notes {
                crate::nlog!("admin executor: VM {key}: {n}");
            }
        }
        Ok(r)
    }
}

/// At `admin serve` start: note when root came up, and release what a
/// crash or a reboot left behind. Logs every line.
pub fn recover_on_start(e: &super::exec::Executor) {
    root_started_at(e.now());
    // Closed first (the Steward on 8f): what a root before this one left
    // open routes nothing until its tables are vouched for again.
    let cfg = e.microvm_cfg();
    let net = match &cfg {
        Ok(c) => e.system_net(c),
        Err(_) => e.system_net_none(),
    };
    for line in super::vmnethost::close_all(&net.state_dir, net.plan.as_ref().map(|p| p.uplink.as_str()), "root start") {
        crate::nlog!("admin executor: {line}");
    }
    let Ok(cfg) = cfg else { return };
    // The host table before anything could turn forwarding on.
    let uplink = net.plan.as_ref().map(|p| p.uplink.clone());
    if let Some(u) = &uplink {
        for line in super::vmnethost::at_root_start(u) {
            crate::nlog!("admin executor: {line}");
        }
    }
    for line in e.with_vm_host(&cfg, recover) {
        crate::nlog!("admin executor: {line}");
    }
    // What a node restart leaves (its VMs, no record): released once root
    // sees their units end.
    spawn_sweep(e);
    if uplink.is_some() {
        // Reopen each live VM's network after a good reload, then watch.
        for line in e.with_vm_host(&cfg, |h| refresh_net(h, &net)) {
            crate::nlog!("admin executor: {line}");
        }
        spawn_net_watch(e);
    }
    if !recovery_waiting(&cfg.data_dir) {
        return;
    }
    // The volume wasn't there: look again until it is (a fresh host each
    // time, so the quota fd is the mounted volume's).
    let e = e.bg_handle();
    let spawned = std::thread::Builder::new().name("k2vm-volume-watch".into()).spawn(move || {
        watch_volume(Duration::from_secs(VOLUME_WATCH_SECS), || {
            let Ok(cfg) = e.microvm_cfg() else { return false };
            // with_vm_host runs (and logs) a held-back recovery first.
            e.with_vm_host(&cfg, |_| ());
            recovery_waiting(&cfg.data_dir)
        })
    });
    if let Err(err) = spawned {
        crate::nlog!("admin executor: VM data volume watch: {err}");
    }
}

/// The network watch ([`super::vmnethost`]): wakes on nftables and
/// address changes, and every [`super::vmnethost::WATCH_SECS`].
fn spawn_net_watch(e: &super::exec::Executor) {
    let e = e.bg_handle();
    let spawned = std::thread::Builder::new().name("k2vm-net-watch".into()).spawn(move || {
        let events = super::vmnethost::NetEvents::open();
        loop {
            events.wait(Duration::from_secs(super::vmnethost::WATCH_SECS));
            // First, without the VM lock (a start can hold it through a
            // long disk prepare): close everything if a VM tap can't be
            // vouched for, the config unreadable included.
            let cfg = e.microvm_cfg();
            let net = match &cfg {
                Ok(c) => e.system_net(c),
                Err(_) => e.system_net_none(),
            };
            for line in super::vmnethost::guard(&net) {
                crate::nlog!("admin executor: {line}");
            }
            let Ok(cfg) = cfg else { continue };
            for line in e.with_vm_host(&cfg, |h| refresh_net(h, &net)) {
                crate::nlog!("admin executor: {line}");
            }
        }
    });
    if let Err(err) = spawned {
        crate::nlog!("admin executor: VM network watch: {err}");
    }
}

// Linux only, like vmdisk's: they fill real jails.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::admin::vm::{VmNetwork, VmSize};
    use crate::admin::vmgrant::{GrantKey, GRANT_REPLAYED};
    use crate::admin::vmimage::{FileHash, ImageManifest, GUEST_CMDLINE};
    use crate::admin::vmnethost::testing::RecordedNet;
    use crate::admin::vmquota::testing::Recorded;
    use k2_node_proto::crypto::{sha256_hex, SigningKey};
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::PathBuf;
    use std::sync::Arc;

    const NOW: i64 = 1_800_000_000;
    const VER: &str = "2026.12.03-1";

    #[test]
    fn setpriv_must_be_new_enough() {
        setpriv_version_ok("setpriv from util-linux 2.39.3\n").unwrap();
        setpriv_version_ok("setpriv from util-linux 2.42.4").unwrap();
        setpriv_version_ok("setpriv from util-linux 2.32").unwrap();
        assert!(setpriv_version_ok("setpriv from util-linux 2.31.1").is_err());
        assert!(setpriv_version_ok("setpriv from util-linux 1.99").is_err());
        assert!(setpriv_version_ok("setpriv (busybox) 1.36").is_err());
        assert!(setpriv_version_ok("").is_err());
    }

    #[test]
    fn the_launcher_must_be_root_s_all_the_way_up() {
        // The host's own setpriv (compute runs Ubuntu: root's, 0755).
        if Path::new("/usr/bin/setpriv").exists() {
            launcher_ready().unwrap();
            // Asked again: the memo answers.
            launcher_ready().unwrap();
        }
        // A copy in a folder that isn't root's: refused before it runs.
        let d = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("k2-vmops-launcher-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        mkdir(&d, 0o755);
        let f = d.join("setpriv");
        std::fs::write(&f, b"#!/bin/sh\necho 'setpriv from util-linux 9.9'\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = launcher_ready_at(&f, 0).unwrap_err();
        assert!(e.contains("owned by uid") || e.contains("writable"), "{e}");
        // A symlink anywhere: refused.
        let l = d.join("link");
        std::os::unix::fs::symlink(&f, &l).unwrap();
        // SAFETY: plain getter.
        let me = unsafe { libc::geteuid() };
        assert!(owned_only_by(&l, me).unwrap_err().contains("symlink"));
        // A group-writable file: refused.
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o775)).unwrap();
        assert!(owned_only_by(&f, me).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The machine with no VM running: no units, no processes; its
    /// quotas recorded.
    #[derive(Default)]
    struct Quiet {
        live: RefCell<Vec<String>>,
        /// Units whose state can't be read.
        unreadable: RefCell<Vec<String>>,
        quota: Recorded,
        net: RecordedNet,
    }

    impl VmProbe for Quiet {
        fn unit_live(&self, unit: &str) -> bool {
            self.live.borrow().iter().any(|u| u == unit) || self.unreadable.borrow().iter().any(|u| u == unit)
        }
        fn unit_state(&self, unit: &str) -> Result<bool, String> {
            if self.unreadable.borrow().iter().any(|u| u == unit) {
                return Err("planted: systemctl show failed".into());
            }
            Ok(self.live.borrow().iter().any(|u| u == unit))
        }
        fn pids(&self, _uid: u32) -> Vec<i32> {
            vec![]
        }
        fn kill(&self, _pid: i32, _uid: u32) {}
        fn exists(&self, path: &Path) -> bool {
            std::fs::symlink_metadata(path).is_ok()
        }
        fn id_named(&self, _id: u32) -> bool {
            false
        }
        fn owner(&self, _path: &Path) -> Option<(u32, u32)> {
            None
        }
        fn any_vm_unit_loaded(&self) -> bool {
            !self.live.borrow().is_empty()
        }
        fn has_entries(&self, dir: &Path) -> bool {
            std::fs::read_dir(dir).map(|mut d| d.next().is_some()).unwrap_or(false)
        }
    }

    struct Fx {
        top: PathBuf,
        cfg: MicroVmConfig,
        state: PathBuf,
        image: VerifiedImage,
        grant_key: SigningKey,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.top);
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

    fn own(u: VmUids) -> VmUids {
        let _ = u;
        // SAFETY: plain getters.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        VmUids { vmm: uid, worker: uid, gid }
    }

    fn fx(tag: &str) -> Fx {
        fx_in(&std::env::temp_dir().canonicalize().unwrap(), tag)
    }

    fn fx_in(base: &Path, tag: &str) -> Fx {
        let top = base.join(format!("k2-vmops-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        mkdir(&top, 0o755);
        let data = top.join("srv");
        let img = data.join("images").join(VER);
        for d in [data.clone(), data.join("images"), img.clone(), data.join("templates")] {
            mkdir(&d, 0o755);
        }
        let files = [
            ("vmlinux", b"kernel".to_vec()),
            ("rootfs.ext4", vec![1u8; 4096]),
            ("toolchain.ext4", vec![2u8; 4096]),
        ];
        for (n, b) in &files {
            put(&img.join(n), b, 0o644);
        }
        put(&data.join("templates/scratch-s.ext4"), &[0u8; 4096], 0o644);
        put(&data.join("templates").join(vmdisk::CACHE_TEMPLATE), &[0u8; 2048], 0o600);
        let image_key = SigningKey::generate().unwrap();
        let fh = |b: &[u8]| FileHash {
            size: b.len() as u64,
            sha256: sha256_hex(b),
        };
        let mut m = ImageManifest {
            ver: VER.into(),
            cmdline: GUEST_CMDLINE.into(),
            kernel: fh(&files[0].1),
            rootfs: fh(&files[1].1),
            toolchain: fh(&files[2].1),
            kid: "i1".into(),
            sig: String::new(),
        };
        m.sign(&image_key).unwrap();
        put(&img.join("manifest.json"), &serde_json::to_vec(&m).unwrap(), 0o644);
        let grant_key = SigningKey::generate().unwrap();
        let cfg = MicroVmConfig {
            firecracker: "/usr/local/libexec/k2-vm/firecracker".into(),
            jailer: "/usr/local/libexec/k2-vm/jailer".into(),
            data_dir: data.clone(),
            mem_overhead_mib: 128,
            ids: Default::default(),
            grant_keys: vec![GrantKey {
                kid: "g1".into(),
                public_key: grant_key.spki_pem(),
            }],
            image_keys: vec![GrantKey {
                kid: "i1".into(),
                public_key: image_key.spki_pem(),
            }],
            host: "pool-host-1".into(),
            net: None,
        };
        let image = crate::admin::vmimage::verify_image(&data, VER, &cfg.image_keys, &cfg.grant_keys, &mut HashMemo::default()).unwrap();
        let state = top.join("state");
        mkdir(&state, 0o700);
        Fx {
            top,
            cfg,
            state,
            image,
            grant_key,
        }
    }

    fn op(f: &Fx, id: &str) -> VmStartOp {
        op_net(f, id, VmNetwork::None)
    }

    fn op_net(f: &Fx, id: &str, network: VmNetwork) -> VmStartOp {
        let start = VmStart {
            key: format!("{id}-g1"),
            size: VmSize::S,
            image: VER.into(),
            network,
            account: "acct-42".into(),
            ws_key: "0123456789abcdef".into(),
            caches: vec!["cargo".into()],
            max_secs: 600,
            secrets: false,
        };
        let mut grant = JobGrant {
            key: start.key.clone(),
            host: "pool-host-1".into(),
            account: start.account.clone(),
            ws_key: start.ws_key.clone(),
            caches: start.caches.clone(),
            size: start.size,
            image: start.image.clone(),
            network: start.network,
            max_secs: start.max_secs,
            issued_at: NOW - 5,
            expires_at: NOW + 295,
            kid: "g1".into(),
            sig: String::new(),
        };
        grant.sign(&f.grant_key).unwrap();
        VmStartOp { start, grant }
    }

    fn host<'a>(f: &'a Fx, probe: &'a Quiet) -> VmHost<'a> {
        VmHost {
            cfg: &f.cfg,
            state_dir: &f.state,
            probe,
            root_started_at: NOW - 3600,
            ids: own,
            worker_bin: Path::new("/usr/local/libexec/k2-node"),
            quota: &probe.quota,
            volume: |_| Ok(()),
            net: &probe.net,
        }
    }

    fn ok_spawn(_p: &VmPlan) -> Result<(), String> {
        Ok(())
    }

    const ACCT: &str = "acct-42";
    const WS: &str = "0123456789abcdef";

    /// A node channel nobody reads (most tests never link the guest).
    fn node() -> OwnedFd {
        UnixStream::pair().unwrap().0.into()
    }

    fn no_link(_l: GuestLink) {}

    fn no_stop(_u: &[String]) {}

    fn rel(h: &VmHost, key: &str) -> Result<VmRelease, AdminRefusal> {
        release_vm(h, key, ACCT, WS, &no_stop)
    }

    fn key(n: u8) -> String {
        format!("{n:02x}").repeat(16)
    }

    fn cache(f: &Fx) -> PathBuf {
        f.cfg.data_dir.join("caches/acct-42/0123456789abcdef/cargo.ext4")
    }

    #[test]
    fn a_start_records_the_grant_and_the_lease_before_the_jail() {
        let f = fx("start");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(1));
        // The spawn sees the grant and the lease already on disk.
        let state = f.state.clone();
        let spawn = move |p: &VmPlan| -> Result<(), String> {
            assert!(std::fs::read_to_string(state.join(USED_FILE)).unwrap().contains(&key(1)));
            let leases = crate::admin::vmlease::read_leases(&state.join(LEASE_FILE)).unwrap();
            assert_eq!(leases.live(&format!("{}-g1", key(1))).unwrap().1.kept.len(), 1);
            assert!(p.jail_root.join("vm.json").exists());
            Ok(())
        };
        let s = start_vm(&h, &o, &f.image, NOW, &spawn, node(), &no_link).unwrap();
        assert_eq!(s.unit, format!("k2vm-{}-g1.service", key(1)));
        assert_eq!(s.new_caches, vec!["cache0".to_string()]);
        assert!(s.throwaway.is_empty());
        // The same grant again: refused, nothing made.
        assert_eq!(start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap_err().code, GRANT_REPLAYED);
        // Released: the jail goes, the cache is root's again, the lease free.
        let r = rel(&h, &o.start.key).unwrap();
        assert!(matches!(r, VmRelease::Released { .. }), "{r:?}");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        assert_eq!(std::fs::metadata(cache(&f)).unwrap().nlink(), 1);
        // Again: nothing left to do.
        assert_eq!(rel(&h, &o.start.key).unwrap(), VmRelease::Released { notes: vec![] });
    }

    #[test]
    fn a_failed_unit_start_undoes_the_jail_and_the_lease_but_not_the_grant() {
        let f = fx("undo");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(2));
        let e = start_vm(&h, &o, &f.image, NOW, &|_p: &VmPlan| Err("refused".into()), node(), &no_link).unwrap_err();
        assert!(e.message.contains("refused"), "{e:?}");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_none());
        assert_eq!(std::fs::metadata(cache(&f)).unwrap().nlink(), 1);
        assert_eq!(start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap_err().code, GRANT_REPLAYED);
    }

    #[test]
    fn a_public_vm_s_network_comes_up_after_its_jail_and_goes_before_it() {
        let f = fx("net");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op_net(&f, &key(30), VmNetwork::Public);
        let tap = crate::admin::vm::tap_name(&o.start.key);
        let spawn = |p: &VmPlan| {
            // The unit starts only once the network is up, the jail made.
            assert_eq!(q.net.log.borrow().len(), 1, "{:?}", q.net.log.borrow());
            assert!(q.net.log.borrow()[0].starts_with(&format!("up {tap} 0 ")));
            assert!(p.jail_root.join("vm.json").exists());
            Ok(())
        };
        start_vm(&h, &o, &f.image, NOW, &spawn, node(), &no_link).unwrap();
        // Release: down before the jail goes; recovery sweeps with what is live.
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Released { .. }));
        assert_eq!(q.net.log.borrow()[1], format!("down {tap}"));
        recover(&h);
        assert_eq!(q.net.log.borrow().last().unwrap(), "sweep ");
        // A VM with network none never touches the network on start.
        q.net.log.borrow_mut().clear();
        let s31 = start_vm(&h, &op(&f, &key(31)), &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        assert!(q.net.log.borrow().is_empty(), "{:?}", q.net.log.borrow());
        // Still running: recovery leaves it, and the sweep keeps its name.
        q.live.borrow_mut().push(s31.unit);
        recover(&h);
        assert_eq!(
            q.net.log.borrow().last().unwrap(),
            &format!("sweep {}", crate::admin::vm::tap_name(&format!("{}-g1", key(31))))
        );
    }

    #[test]
    fn a_failed_network_undoes_the_start_and_a_failed_undo_keeps_the_lease() {
        let f = fx("net-undo");
        let q = Quiet::default();
        let h = host(&f, &q);
        *q.net.fail_up.borrow_mut() = true;
        let o = op_net(&f, &key(32), VmNetwork::Public);
        let e = start_vm(&h, &o, &f.image, NOW, &|_p: &VmPlan| panic!("no unit without its network"), node(), &no_link).unwrap_err();
        assert!(e.message.contains("the VM's network: planted up failure"), "{e:?}");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_none());
        // The undo itself fails: the lease stays for the release to finish.
        *q.net.fail_down.borrow_mut() = true;
        let o = op_net(&f, &key(33), VmNetwork::Public);
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap_err();
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_some());
        let e = rel(&h, &o.start.key).unwrap_err();
        assert!(e.message.contains("planted down failure"), "{e:?}");
        assert!(crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE))
            .unwrap()
            .live(&o.start.key)
            .is_some());
        *q.net.fail_down.borrow_mut() = false;
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Released { .. }));
    }

    #[test]
    fn two_starts_with_one_grant_at_once_make_one_vm() {
        let f = Arc::new(fx("race-grant"));
        let o = Arc::new(op(&f, &key(3)));
        for _round in 0..5 {
            let _ = std::fs::remove_file(f.state.join(USED_FILE));
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (f, o, b) = (f.clone(), o.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let q = Quiet::default();
                        let h = host(&f, &q);
                        b.wait();
                        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).map(|_| ()).map_err(|e| e.code)
                    })
                })
                .collect();
            let rs: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
            assert_eq!(rs.iter().filter(|r| r.is_ok()).count(), 1, "{rs:?}");
            assert!(rs.iter().any(|r| r.as_ref().err().map(String::as_str) == Some(GRANT_REPLAYED)), "{rs:?}");
            let q = Quiet::default();
            assert!(matches!(rel(&host(&f, &q), &o.start.key).unwrap(), VmRelease::Released { .. }));
        }
    }

    #[test]
    fn two_vms_of_one_account_at_once_never_share_its_cache() {
        let f = Arc::new(fx("race-cache"));
        for round in 0..5u8 {
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let keys = [key(10 + 2 * round), key(11 + 2 * round)];
            let handles: Vec<_> = keys
                .iter()
                .map(|k| {
                    let (f, b, o) = (f.clone(), barrier.clone(), op(&f, k));
                    std::thread::spawn(move || {
                        let q = Quiet::default();
                        let h = host(&f, &q);
                        b.wait();
                        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap()
                    })
                })
                .collect();
            let rs: Vec<VmStarted> = handles.into_iter().map(|t| t.join().unwrap()).collect();
            // One holds the account's cache, the other a throwaway copy.
            assert_eq!(rs.iter().filter(|s| s.throwaway.is_empty()).count(), 1, "{rs:?}");
            let ino = std::fs::metadata(cache(&f)).unwrap().ino();
            let holders = keys
                .iter()
                .filter(|k| {
                    std::fs::metadata(f.cfg.data_dir.join("jail/firecracker").join(format!("{k}-g1/root/cache0.ext4")))
                        .unwrap()
                        .ino()
                        == ino
                })
                .count();
            assert_eq!(holders, 1);
            let q = Quiet::default();
            for k in &keys {
                assert!(matches!(rel(&host(&f, &q), &format!("{k}-g1")).unwrap(), VmRelease::Released { .. }));
            }
            assert_eq!(std::fs::metadata(cache(&f)).unwrap().nlink(), 1);
        }
    }

    #[test]
    fn release_waits_for_the_unit_and_root_start_recovers_what_is_left() {
        let f = fx("recover");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(4));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let unit = format!("k2vm-{}.service", o.start.key);
        q.live.borrow_mut().push(unit.clone());
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Stopping { .. }));
        // A recovery while it runs leaves it alone.
        assert!(recover(&h).iter().any(|l| l.contains("still running")));
        assert!(f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        // Root crashed; the unit is gone (a reboot): the next start cleans up.
        q.live.borrow_mut().clear();
        let lines = recover(&h);
        assert!(lines.iter().any(|l| l.contains("released")), "{lines:?}");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        assert_eq!(std::fs::metadata(cache(&f)).unwrap().nlink(), 1);
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_none());
    }

    fn leased(f: &Fx, key: &str) -> bool {
        crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap().live(key).is_some()
    }

    const PAST_GRACE: i64 = NOW + SWEEP_START_GRACE_SECS + 1;

    /// The node-restart gap: a VM whose units root sees ended is released
    /// by the sweep, with no ask from the node; one still running is
    /// untouched.
    #[test]
    fn the_sweep_releases_an_ended_vm_and_leaves_a_running_one() {
        let f = fx("sweep-ended");
        let q = Quiet::default();
        let h = host(&f, &q);
        let (ended, running) = (op(&f, &key(70)), op(&f, &key(71)));
        for o in [&ended, &running] {
            start_vm(&h, o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        }
        q.live.borrow_mut().push(format!("k2vm-{}.service", running.start.key));
        let lines = sweep(&h, PAST_GRACE);
        assert!(lines.iter().any(|l| l.contains(&ended.start.key) && l.contains("released by the sweep")), "{lines:?}");
        assert!(!lines.iter().any(|l| l.contains(&running.start.key)), "a running VM says nothing: {lines:?}");
        assert!(!leased(&f, &ended.start.key), "the ended VM's lease is released");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&ended.start.key).exists());
        assert!(leased(&f, &running.start.key), "the running VM's lease stays");
        assert!(f.cfg.data_dir.join("jail/firecracker").join(&running.start.key).exists());
        // A running worker alone keeps it too.
        q.live.borrow_mut().clear();
        q.live.borrow_mut().push(worker_unit(&running.start.key));
        sweep(&h, PAST_GRACE);
        assert!(leased(&f, &running.start.key), "its worker still runs");
        // Once both have ended, the next sweep releases it; then nothing to say.
        q.live.borrow_mut().clear();
        assert!(sweep(&h, PAST_GRACE).iter().any(|l| l.contains("released by the sweep")));
        assert!(!leased(&f, &running.start.key));
        assert!(sweep(&h, PAST_GRACE).is_empty());
    }

    /// The Steward: a VM still starting isn't released, whatever its units
    /// read as.
    #[test]
    fn the_sweep_leaves_a_starting_vm_alone() {
        let f = fx("sweep-starting");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(72));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        // No unit loaded yet, inside the grace: untouched, nothing logged.
        for now in [NOW, NOW + 1, NOW + SWEEP_START_GRACE_SECS - 1] {
            assert!(sweep(&h, now).is_empty(), "{now}");
            assert!(leased(&f, &o.start.key), "{now}: still starting");
            assert!(f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        }
        // A clock that went back keeps it too.
        assert!(sweep(&h, NOW - 1000).is_empty());
        assert!(leased(&f, &o.start.key));
    }

    /// The Steward: a unit whose state root can't read isn't released,
    /// and the sweep says so.
    #[test]
    fn the_sweep_leaves_an_unreadable_unit_alone_and_logs_it() {
        let f = fx("sweep-unreadable");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(73));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        for unit in [format!("k2vm-{}.service", o.start.key), worker_unit(&o.start.key)] {
            q.unreadable.borrow_mut().clear();
            q.unreadable.borrow_mut().push(unit.clone());
            let lines = sweep(&h, PAST_GRACE);
            assert!(lines.iter().any(|l| l.contains(&o.start.key) && l.contains("can't read") && l.contains(&unit) && l.contains("left alone")), "{unit}: {lines:?}");
            assert!(leased(&f, &o.start.key), "{unit}: the lease stays");
            assert!(f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists(), "{unit}: the jail stays");
        }
        q.unreadable.borrow_mut().clear();
        assert!(sweep(&h, PAST_GRACE).iter().any(|l| l.contains("released by the sweep")));
    }

    /// A release that fails keeps the lease and says so; the next sweep
    /// finishes it.
    #[test]
    fn a_failed_sweep_release_keeps_the_lease_and_logs() {
        let f = fx("sweep-fail");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(74));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let broken = Quiet {
            quota: Recorded {
                fail_project: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = sweep(&host(&f, &broken), PAST_GRACE);
        assert!(lines.iter().any(|l| l.contains(&o.start.key) && l.contains("release failed") && l.contains("the lease stays")), "{lines:?}");
        assert!(leased(&f, &o.start.key));
        assert!(sweep(&h, PAST_GRACE).iter().any(|l| l.contains("released by the sweep")));
        assert!(!leased(&f, &o.start.key));
    }

    /// No data volume: the sweep touches nothing and says nothing (the
    /// held-back recovery owns that case).
    #[test]
    fn the_sweep_touches_nothing_without_the_volume() {
        let f = fx("sweep-novol");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(75));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let gone = VmHost { volume: |_| Err("not mounted".into()), ..host(&f, &q) };
        assert!(sweep(&gone, PAST_GRACE).is_empty());
        assert!(leased(&f, &o.start.key));
    }

    /// The Steward's release order, broken by a crash after each step:
    /// root's next start finishes it.
    #[test]
    fn a_crash_part_way_through_a_release_is_finished_at_root_start() {
        let f = fx("crash");
        let q = Quiet::default();
        let h = host(&f, &q);
        let ids = own(VmUids { vmm: 0, worker: 0, gid: 0 });
        let c = cache(&f);
        for (n, step) in ["tree gone", "cache back in project 0", "cache given back"].into_iter().enumerate() {
            let o = op(&f, &key(40 + n as u8));
            start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
            assert_eq!(q.quota.project_of(std::fs::metadata(&c).unwrap().ino()), Some(ids.gid));
            assert_ne!(q.quota.limit_of(QuotaKind::Project, ids.gid), Some(0));
            // The crash: the steps up to `step` done, nothing after.
            std::fs::remove_dir_all(f.cfg.data_dir.join("jail/firecracker").join(&o.start.key)).unwrap();
            if n >= 1 {
                q.quota.set_project(&std::fs::File::open(&c).unwrap(), 0).unwrap();
            }
            if n >= 2 {
                std::fs::set_permissions(&c, std::fs::Permissions::from_mode(0o600)).unwrap();
            }
            let lines = recover(&h);
            assert!(lines.iter().any(|l| l.contains("released")), "{step}: {lines:?}");
            let m = std::fs::metadata(&c).unwrap();
            assert_eq!((m.mode() & 0o7777, m.nlink()), (0o600, 1), "{step}: given back");
            assert_eq!(q.quota.project_of(m.ino()), Some(0), "{step}: project 0");
            assert_eq!(q.quota.limit_of(QuotaKind::Project, ids.gid), Some(0), "{step}: cleared");
            assert_eq!(q.quota.limit_of(QuotaKind::User, ids.vmm), Some(0), "{step}: cleared");
            let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
            assert!(leases.live(&o.start.key).is_none(), "{step}");
        }
    }

    /// The ids stay leased until the volume has freed the VM's blocks.
    #[test]
    fn the_lease_is_held_until_the_volume_has_freed_the_vm_s_blocks() {
        let f = fx("freeing");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(7));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let ids = own(VmUids { vmm: 0, worker: 0, gid: 0 });
        q.quota.set_usage(QuotaKind::User, ids.vmm, 4096);
        let VmRelease::Stopping { why } = rel(&h, &o.start.key).unwrap() else {
            panic!("released while blocks were held")
        };
        assert!(why.contains("holds 4096 bytes"), "{why}");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists(), "torn down already");
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_some());
        q.quota.set_usage(QuotaKind::User, ids.vmm, 0);
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Released { .. }));
    }

    #[test]
    fn a_leftover_is_logged_loudly_once_and_the_ids_stay_held() {
        let k = format!("{}-g1", key(8));
        let t0 = Instant::now();
        assert_eq!(note_freeing(&k, "uid 1 holds 4096 bytes", t0), (0, None));
        assert_eq!(note_freeing(&k, "uid 1 holds 4096 bytes", t0 + Duration::from_secs(59)).1, None);
        let (secs, loud) = note_freeing(&k, "uid 1 holds 4096 bytes", t0 + Duration::from_secs(61));
        assert_eq!(secs, 61);
        let loud = loud.expect("loud past the bound");
        assert!(
            loud.contains("LEFTOVER") && loud.contains("uid 1 holds 4096 bytes") && loud.contains(&k),
            "{loud}"
        );
        assert_eq!(note_freeing(&k, "uid 1 holds 4096 bytes", t0 + Duration::from_secs(600)), (600, None), "once");
        freeing_done(&k);
        assert_eq!(note_freeing(&k, "x", t0 + Duration::from_secs(700)), (0, None), "a new count");
        freeing_done(&k);
    }

    /// A leftover (its usage planted here; a real file in the root test
    /// below) keeps the ids leased however long it stays.
    #[test]
    fn a_vm_s_leftover_keeps_its_ids_leased() {
        let f = fx("leftover");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(83));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let ids = own(VmUids { vmm: 0, worker: 0, gid: 0 });
        q.quota.set_usage(QuotaKind::User, ids.vmm, 1 << 20);
        for _ in 0..3 {
            let VmRelease::Stopping { why } = rel(&h, &o.start.key).unwrap() else {
                panic!("released with a leftover")
            };
            assert!(why.contains(&format!("uid {} holds 1048576 bytes", ids.vmm)), "{why}");
        }
        // Past the bound: logged once, still held.
        freeing().lock().unwrap().get_mut(&o.start.key).unwrap().0 -= Duration::from_secs(FREEING_LOUD_SECS + 1);
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Stopping { .. }));
        assert!(freeing().lock().unwrap()[&o.start.key].1, "logged");
        assert!(
            recover(&h).iter().any(|l| l.contains("still running") || l.contains("still shows")),
            "recover holds it too"
        );
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_some());
        // Gone: released, and the count forgotten.
        q.quota.set_usage(QuotaKind::User, ids.vmm, 0);
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Released { .. }));
        assert!(!freeing().lock().unwrap().contains_key(&o.start.key));
    }

    /// The root test's ids (`K2_VMW_TEST_IDS=worker:gid`; the VMM's one
    /// below; default the spike's ids on a pool host).
    fn root_ids(_u: VmUids) -> VmUids {
        let (w, g) = std::env::var("K2_VMW_TEST_IDS")
            .ok()
            .and_then(|v| v.split_once(':').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))))
            .unwrap_or((2_000_000_002u32, 2_000_000_000u32));
        VmUids { vmm: w - 1, worker: w, gid: g }
    }

    /// Release on the real volume (`K2_VMQ_DIR`, XFS with prjquota and
    /// usrquota), as root: run on a pool host. A start and release at once
    /// (deferred frees), then a planted leftover file of the VMM's uid.
    #[test]
    fn as_root_release_waits_for_the_volume_and_holds_a_leftover() {
        use crate::admin::vmquota::FsQuota;
        let Some(base) = std::env::var_os("K2_VMQ_DIR").map(PathBuf::from) else {
            eprintln!("skipped: K2_VMQ_DIR (an XFS with prjquota and usrquota) is not set");
            return;
        };
        // SAFETY: plain getter.
        assert_eq!(unsafe { libc::geteuid() }, 0, "the root test needs root");
        let f = fx_in(&base, "root");
        let fsq = FsQuota::open(&f.cfg.data_dir).unwrap();
        let q = Quiet::default();
        let h = VmHost {
            quota: &fsq,
            ids: root_ids,
            ..host(&f, &q)
        };
        let ids = root_ids(VmUids { vmm: 0, worker: 0, gid: 0 });
        let used = || (fsq.used(QuotaKind::Project, ids.gid).unwrap(), fsq.used(QuotaKind::User, ids.vmm).unwrap());
        assert_eq!(used(), (0, 0), "ids in use on this box");
        let release_until_done = |k: &str| {
            let t = Instant::now();
            let mut stopping = Vec::new();
            loop {
                match rel(&h, k).unwrap() {
                    VmRelease::Released { .. } => return (t.elapsed(), stopping),
                    VmRelease::Stopping { why } => stopping.push(why),
                }
                assert!(t.elapsed() < Duration::from_secs(10), "{stopping:?}");
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        // 1. Start, the VMM fills its own file (as the jailer's VMM could),
        // release at once.
        let o = op(&f, &key(50));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let j = f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).join("root");
        let x = std::fs::File::create(j.join("x")).unwrap();
        x.set_len(0).unwrap();
        std::io::Write::write_all(&mut &x, &vec![7u8; 32 << 20]).unwrap();
        x.sync_all().unwrap();
        // SAFETY: fchown on our fd.
        assert_eq!(unsafe { libc::fchown(x.as_raw_fd(), ids.vmm, ids.gid) }, 0);
        drop(x);
        eprintln!("before the release: project/uid hold {:?}", used());
        let (took, stopping) = release_until_done(&o.start.key);
        eprintln!("released in {took:?}; stopping answers before it: {}: {:?}", stopping.len(), stopping.first());
        assert_eq!(used(), (0, 0));

        // 2. A leftover file of the VMM's uid outside the jail.
        let o = op(&f, &key(51));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let left = f.cfg.data_dir.join("leftover");
        let l = std::fs::File::create(&left).unwrap();
        std::io::Write::write_all(&mut &l, &vec![7u8; 1 << 20]).unwrap();
        l.sync_all().unwrap();
        // SAFETY: fchown on our fd.
        assert_eq!(unsafe { libc::fchown(l.as_raw_fd(), ids.vmm, ids.gid) }, 0);
        drop(l);
        let VmRelease::Stopping { why } = rel(&h, &o.start.key).unwrap() else {
            panic!("released with a leftover")
        };
        eprintln!("with a leftover: {why}");
        assert!(why.contains(&format!("uid {} holds", ids.vmm)), "{why}");
        freeing().lock().unwrap().get_mut(&o.start.key).unwrap().0 -= Duration::from_secs(FREEING_LOUD_SECS + 1);
        let VmRelease::Stopping { why } = rel(&h, &o.start.key).unwrap() else {
            panic!()
        };
        eprintln!("past the bound (logged once, above): {why}");
        assert!(freeing().lock().unwrap()[&o.start.key].1);
        assert!(crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE))
            .unwrap()
            .live(&o.start.key)
            .is_some());
        std::fs::remove_file(&left).unwrap();
        let (took, _) = release_until_done(&o.start.key);
        eprintln!("leftover removed: released in {took:?}");
        assert_eq!(used(), (0, 0));
    }

    fn not_mounted(_d: &Path) -> Result<(), String> {
        Err(format!(
            "{}: the data folder is on ext4, not the quota'd XFS",
            crate::admin::vmquota::NOT_MOUNTED
        ))
    }

    /// Without the quota'd XFS at data_dir: no start, and Release and
    /// recovery touch nothing under it, nor the lease; once it's back, the
    /// held-back recovery runs (the Steward, m_Thtmo1WcKw).
    #[test]
    fn without_the_data_volume_nothing_under_it_is_touched() {
        let f = fx("unmounted");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(12));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let gone = VmHost {
            volume: not_mounted,
            ..host(&f, &q)
        };
        let snap = || {
            let mut v = Vec::new();
            let mut stack = vec![f.cfg.data_dir.clone()];
            while let Some(d) = stack.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    let m = std::fs::symlink_metadata(e.path()).unwrap();
                    v.push((e.path(), m.ino(), m.mode(), m.nlink(), m.len()));
                    if m.is_dir() {
                        stack.push(e.path());
                    }
                }
            }
            v.sort();
            (
                v,
                std::fs::read(f.state.join(LEASE_FILE)).unwrap(),
                q.quota.projects.borrow().len(),
                q.quota.limits.borrow().len(),
            )
        };
        let before = snap();
        let VmRelease::Stopping { why } = rel(&gone, &o.start.key).unwrap() else {
            panic!("released without the volume")
        };
        assert!(why.starts_with("VM data volume not mounted"), "{why}");
        let lines = recover(&gone);
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("VM data volume not mounted") && l.contains("recovery waits")),
            "{lines:?}"
        );
        let o2 = op(&f, &key(13));
        assert_eq!(start_vm(&gone, &o2, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap_err().code, VM_NOT_READY);
        assert_eq!(snap(), before, "no create, no delete, no lease change, no quota call");
        assert!(
            !std::fs::read_to_string(f.state.join(USED_FILE)).unwrap_or_default().contains(&key(13)),
            "the grant isn't spent"
        );
        // Mounted again: the held-back recovery runs (the unit is gone).
        assert!(recover_if_waiting(&gone).is_empty(), "still not there");
        let lines = recover_if_waiting(&h);
        assert!(lines.iter().any(|l| l.contains("released")), "{lines:?}");
        assert!(recover_if_waiting(&h).is_empty(), "once");
    }

    /// The volume comes back while the box is quiet: the watch runs the
    /// held-back recovery on its own, then stops.
    #[test]
    fn the_volume_watch_recovers_a_quiet_box_once_the_volume_is_back() {
        static LOOKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        fn back_on_the_third_look(_d: &Path) -> Result<(), String> {
            match LOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) {
                0..=2 => Err(format!("{}: not yet", crate::admin::vmquota::NOT_MOUNTED)),
                _ => Ok(()),
            }
        }
        let f = fx("watch");
        let q = Quiet::default();
        let o = op(&f, &key(14));
        start_vm(&host(&f, &q), &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let gone = VmHost {
            volume: not_mounted,
            ..host(&f, &q)
        };
        recover(&gone);
        assert!(recovery_waiting(&f.cfg.data_dir));
        let mut ticks = 0;
        let mut lines = Vec::new();
        watch_volume(Duration::from_millis(1), || {
            ticks += 1;
            let h = VmHost {
                volume: back_on_the_third_look,
                ..host(&f, &q)
            };
            lines.extend(recover_if_waiting(&h));
            recovery_waiting(&f.cfg.data_dir)
        });
        assert!(ticks >= 2, "it waited for the volume: {ticks} looks");
        assert!(lines.iter().any(|l| l.contains("released")), "{lines:?}");
        assert!(!recovery_waiting(&f.cfg.data_dir), "the watch stops");
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_none(), "no stale lease");
    }

    /// A release that can't give the cache back keeps the lease (and the
    /// limits), so the ids aren't leased again; the next release finishes.
    #[test]
    fn a_release_that_fails_part_way_keeps_the_lease() {
        let f = fx("halfway");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(6));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let broken = Quiet {
            quota: Recorded {
                fail_project: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let e = rel(&host(&f, &broken), &o.start.key).unwrap_err();
        assert!(e.message.contains("give back"), "{e:?}");
        assert!(broken.quota.limits.borrow().is_empty(), "no limit cleared");
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_some());
        // The cache isn't free for the account's next VM meanwhile.
        assert!(cache_free(&cache(&f), &f.cfg.data_dir).is_none());
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Released { .. }));
        let ids = own(VmUids { vmm: 0, worker: 0, gid: 0 });
        assert_eq!(q.quota.limit_of(QuotaKind::Project, ids.gid), Some(0));
        assert!(cache_free(&cache(&f), &f.cfg.data_dir).is_some());
    }

    #[test]
    fn a_grown_cache_is_cut_back_at_release() {
        let f = fx("grow");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(5));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        std::fs::OpenOptions::new().write(true).open(cache(&f)).unwrap().set_len(1 << 20).unwrap();
        let VmRelease::Released { notes } = rel(&h, &o.start.key).unwrap() else {
            panic!()
        };
        assert!(notes.iter().any(|n| n.contains("cut back to 2048")), "{notes:?}");
        assert_eq!(std::fs::metadata(cache(&f)).unwrap().len(), 2048);
    }

    #[test]
    fn ops_take_only_fresh_keys_and_the_op_parses_strictly() {
        let f = fx("keys");
        let q = Quiet::default();
        let h = host(&f, &q);
        assert_eq!(rel(&h, "4f2a9c1d0e7b4a55-g1").unwrap_err().code, code::BAD_ARGS);
        let mut v = serde_json::to_value(op(&f, &key(80))).unwrap();
        v["uid"] = json!(0);
        assert!(serde_json::from_value::<VmStartOp>(v).is_err());
    }

    #[test]
    fn only_the_vm_s_account_and_workspace_may_stop_or_release_it() {
        let f = fx("owner");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(81));
        let k = &o.start.key;
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node(), &no_link).unwrap();
        let stopped = std::cell::RefCell::new(Vec::<String>::new());
        let stop = |u: &[String]| stopped.borrow_mut().extend(u.iter().cloned());
        for (acct, ws) in [("acct-43", WS), (ACCT, "fedcba9876543210"), ("", ""), ("acct-43", "fedcba9876543210")] {
            assert_eq!(stop_vm(&h, k, acct, ws, &stop).unwrap_err().code, VM_NOT_YOURS, "{acct} {ws}");
            assert_eq!(release_vm(&h, k, acct, ws, &stop).unwrap_err().code, VM_NOT_YOURS, "{acct} {ws}");
        }
        // Refused before anything was stopped; the VM is untouched.
        assert!(stopped.borrow().is_empty());
        assert!(f.cfg.data_dir.join("jail/firecracker").join(k).exists());
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        let (_, l) = leases.live(k).unwrap();
        assert_eq!((l.account.as_str(), l.ws_key.as_str()), (ACCT, WS), "the lease records the grant's");
        // A key with no VM: nothing to stop.
        assert_eq!(stop_vm(&h, &format!("{}-g1", key(82)), ACCT, WS, &stop).unwrap_err().code, VM_UNKNOWN);
        // The owner: both units are told to stop, and the release goes through.
        assert_eq!(stop_vm(&h, k, ACCT, WS, &stop).unwrap(), format!("k2vm-{k}.service"));
        assert_eq!(*stopped.borrow(), [format!("k2vm-{k}.service"), format!("k2vmw-{k}.service")]);
        assert!(matches!(release_vm(&h, k, ACCT, WS, &stop).unwrap(), VmRelease::Released { .. }));
        // A lease from before the binding is no one's.
        let mut old = crate::admin::vmlease::VmLease {
            key: k.clone(),
            unit: String::new(),
            jail: PathBuf::new(),
            leased_at: 0,
            released: false,
            held: None,
            kept: vec![],
            kept_sizes: Default::default(),
            account: String::new(),
            ws_key: String::new(),
        };
        assert!(!owned_by(&old, "", ""));
        old.account = ACCT.into();
        old.ws_key = WS.into();
        assert!(owned_by(&old, ACCT, WS));
    }

    static LAUNCHED: Mutex<Vec<Vec<String>>> = Mutex::new(Vec::new());
    static STOPPED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// The worker's unit, stood in by `cat`: the guest's bytes come out on
    /// the node's channel.
    fn cat_launch(argv: &[String], guest: OwnedFd, node: OwnedFd) -> Result<std::process::Child, String> {
        LAUNCHED.lock().unwrap().push(argv.to_vec());
        std::process::Command::new("/bin/cat")
            .stdin(std::process::Stdio::from(guest))
            .stdout(std::process::Stdio::from(node))
            .spawn()
            .map_err(|e| e.to_string())
    }

    fn record_stop(units: &[String]) {
        STOPPED.lock().unwrap().extend(units.iter().cloned());
    }

    fn stopped(key: &str) -> bool {
        STOPPED.lock().unwrap().iter().any(|u| u.contains(key))
    }

    #[test]
    fn the_guest_link_takes_the_vmm_s_dial_then_starts_the_worker() {
        let f = fx("link");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(9));
        let (node_near, mut node_far) = UnixStream::pair().unwrap();
        let got: Mutex<Option<GuestLink>> = Mutex::new(None);
        start_vm(&h, &o, &f.image, NOW, &ok_spawn, node_near.into(), &|l| *got.lock().unwrap() = Some(l)).unwrap();
        let link = got.lock().unwrap().take().unwrap();
        let path = link.path.clone();
        let short = format!("/proc/self/fd/{}/v.sock_52", link.dir.as_raw_fd());
        // The listener is in the jail, the VMM's, 0600, before the VMM runs.
        assert_eq!(path, f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).join("root/v.sock_52"));
        let m = std::fs::symlink_metadata(&path).unwrap();
        assert!(std::os::unix::fs::FileTypeExt::is_socket(&m.file_type()));
        assert_eq!(m.mode() & 0o777, 0o600);
        let t = std::thread::spawn(move || run_link(link, cat_launch, record_stop, Duration::from_secs(10)));
        // The "VMM" (this test's ids, as the lease's are mapped) dials.
        let mut dial = UnixStream::connect(&short).unwrap();
        dial.write_all(b"frames").unwrap();
        let mut buf = [0u8; 6];
        node_far.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"frames");
        drop(dial);
        let line = t.join().unwrap();
        assert!(line.contains("frame worker k2vmw-") && line.contains("ended"), "{line}");
        assert!(!path.exists(), "the listener is unlinked after the dial");
        assert!(!stopped(&o.start.key));
        let argv = LAUNCHED
            .lock()
            .unwrap()
            .iter()
            .find(|a| a.iter().any(|x| x.contains(&o.start.key)))
            .cloned()
            .unwrap();
        assert_eq!(
            argv[argv.len() - 3..],
            [
                "vm-worker".to_string(),
                own(VmUids { vmm: 0, worker: 0, gid: 0 }).worker.to_string(),
                own(VmUids { vmm: 0, worker: 0, gid: 0 }).gid.to_string()
            ]
        );
        assert!(matches!(rel(&h, &o.start.key).unwrap(), VmRelease::Released { .. }));
    }

    fn lone_link(tag: &str, k: &str, vmm: (u32, u32)) -> (GuestLink, UnixStream) {
        let d = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("k2-vmops-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        mkdir(&d, 0o755);
        let (listener, dir, path) = bind_guest(&d, own(VmUids { vmm: 0, worker: 0, gid: 0 })).unwrap();
        let (near, far) = UnixStream::pair().unwrap();
        pending_set(k, true);
        let link = GuestLink {
            key: k.into(),
            vm_unit: format!("k2vm-{k}.service"),
            worker_unit: format!("k2vmw-{k}.service"),
            vmm,
            argv: vec!["systemd-run".into()],
            listener,
            dir,
            path,
            node: near.into(),
        };
        (link, far)
    }

    #[test]
    fn a_dial_from_anyone_but_the_vmm_stops_the_vm() {
        let k = format!("{}-g1", key(20));
        // SAFETY: plain getters.
        let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let (link, mut node_far) = lone_link("wrong-peer", &k, (uid + 1, gid));
        let short = format!("/proc/self/fd/{}/v.sock_52", link.dir.as_raw_fd());
        let t = std::thread::spawn(move || run_link(link, cat_launch, record_stop, Duration::from_secs(10)));
        let _dial = UnixStream::connect(&short).unwrap();
        let line = t.join().unwrap();
        assert!(line.contains("not the VMM's") && line.contains("stopped"), "{line}");
        assert!(stopped(&k));
        assert!(!LAUNCHED.lock().unwrap().iter().any(|a| a.iter().any(|x| x.contains(&k))));
        // The node's channel is closed: it sees the end.
        let mut b = Vec::new();
        assert_eq!(node_far.read_to_end(&mut b).unwrap(), 0);
        let (link, _f) = lone_link("wrong-gid", &format!("{}-g1", key(21)), (uid, gid + 1));
        let short = format!("/proc/self/fd/{}/v.sock_52", link.dir.as_raw_fd());
        let t = std::thread::spawn(move || run_link(link, cat_launch, record_stop, Duration::from_secs(10)));
        let _dial = UnixStream::connect(&short).unwrap();
        assert!(t.join().unwrap().contains("not the VMM's"));
    }

    #[test]
    fn no_dial_in_time_stops_the_vm_and_a_release_ends_the_wait() {
        // SAFETY: plain getters.
        let ids = unsafe { (libc::geteuid(), libc::getegid()) };
        let k = format!("{}-g1", key(22));
        let (link, _f) = lone_link("no-dial", &k, ids);
        let line = run_link(link, cat_launch, record_stop, Duration::from_millis(300));
        assert!(line.contains("no dial from the guest"), "{line}");
        assert!(stopped(&k));
        let k = format!("{}-g1", key(23));
        let (link, _f) = lone_link("cancel", &k, ids);
        let t0 = Instant::now();
        let t = std::thread::spawn(move || run_link(link, cat_launch, record_stop, Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(100));
        pending_set(&k, false);
        assert!(t.join().unwrap().contains("released"));
        assert!(t0.elapsed() < Duration::from_secs(5), "cancelled, not timed out");
    }

    #[test]
    fn a_vm_start_needs_exactly_the_node_s_socket() {
        assert_eq!(node_channel(vec![]).unwrap_err().code, code::MALFORMED);
        assert_eq!(node_channel(vec![node(), node()]).unwrap_err().code, code::MALFORMED);
        let f = std::fs::File::open("/dev/null").unwrap();
        assert_eq!(node_channel(vec![f.into()]).unwrap_err().code, code::MALFORMED);
        node_channel(vec![node()]).unwrap();
    }
}
