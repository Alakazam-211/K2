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
//! 4. the VMM unit is started from the plan.
//!
//! A failure after step 2 undoes the jail and releases the lease. The
//! grant stays used: one grant, one VM attempt.
//!
//! **Release** never blocks: it stops the unit (`--no-block`) and answers
//! "stopping" until the unit is gone and no process runs as the VM's ids;
//! then it gives the kept caches back to root (cut back to their
//! attach-time size if they grew) and deletes the jail ([`vmdisk::teardown`]),
//! and releases the lease. **At root start**, every unreleased lease whose
//! unit is gone (a root crash, a host reboot, a lost VM) is released the
//! same way, and each cache handed back is logged.
//!
//! Not ready, so every `VmStart` is refused, until each VM's disks can be
//! held to a project quota ([`quota_ready`], step 8e3).

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use k2_node_proto::admin::{code, AdminRefusal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::vm::{plan, valid_fresh_key, MicroVmConfig, VerifiedImage, VmPlan, VmStart, VmUids, VM_UNIT_PREFIX};
use super::vmdisk;
use super::vmgrant::{read_used, verify_grant, write_used, JobGrant, USED_FILE};
use super::vmimage::HashMemo;
use super::vmlease::{lease, read_leases_checked, release, set_kept, write_leases, VmLeaseFile, VmProbe, LEASE_FILE};

pub const VM_NOT_READY: &str = "vm_not_ready";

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

/// Can each VM's disks be held to a project quota on `data_dir`? Not by
/// this executor: until it sets one per VM (step 8e3, and prjquota proven
/// on the data volume), no VM starts (the Steward's ruling).
pub fn quota_ready(_cfg: &MicroVmConfig) -> Result<(), String> {
    Err("this executor sets no per-VM project quota, so no VM starts here".into())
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
}

impl VmHost<'_> {
    fn jail_base(&self) -> std::path::PathBuf {
        self.cfg.data_dir.join("jail")
    }
}

/// Is the account cache at `p` free to attach (root's, one name), and its
/// size; `None`: another VM holds it. A missing cache starts from the
/// template.
fn cache_free(p: &Path, data_dir: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: plain getter.
    let me = unsafe { libc::geteuid() };
    match std::fs::symlink_metadata(p) {
        Ok(m) => (m.is_file() && m.uid() == me && m.nlink() == 1).then_some(m.size()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(
            std::fs::metadata(data_dir.join("templates").join(vmdisk::CACHE_TEMPLATE))
                .map(|m| m.size())
                .unwrap_or(0),
        ),
        Err(_) => None,
    }
}

/// Start a VM (see the module doc). `spawn` starts the VMM unit from the
/// plan, and stops it again if it can't.
pub fn start_vm(h: &VmHost, op: &VmStartOp, image: &VerifiedImage, now: i64, spawn: &dyn Fn(&VmPlan) -> Result<(), String>) -> Result<VmStarted, AdminRefusal> {
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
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
    let (_, uids) = lease(&mut leases, &h.cfg.ids, &h.jail_base(), &key, now, h.probe)?;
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
    write_leases(&lease_path, &leases).map_err(|e| refuse(code::FAILED, format!("record the lease: {e}")))?;
    // 3, 4. The jail, then the unit; undone on any failure.
    let r = serde_json::to_vec_pretty(&p.vm_config)
        .map_err(|e| refuse(code::FAILED, format!("vm.json: {e}")))
        .and_then(|vm_json| vmdisk::prepare(&h.cfg.data_dir, &p, image, uids, &vm_json))
        .and_then(|prep| spawn(&p).map(|()| prep).map_err(|e| refuse(code::FAILED, format!("start {}: {e}", p.unit))));
    match r {
        Ok(prep) => Ok(VmStarted {
            unit: p.unit,
            copied: prep.copied,
            new_caches: prep.new_caches,
            throwaway,
        }),
        Err(e) => {
            if let Err(t) = vmdisk::teardown(&h.cfg.data_dir, &key, &kept) {
                crate::nlog!("admin executor: VM {key}: undo after a failed start: {t}");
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
    let Some((i, l)) = leases.live(key) else {
        return Ok(VmRelease::Released { notes: vec![] });
    };
    if h.probe.unit_live(&l.unit) {
        return Ok(VmRelease::Stopping {
            why: format!("{} is still loaded", l.unit),
        });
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
    let notes = vmdisk::teardown(&h.cfg.data_dir, key, &l.kept_sized()).map_err(|e| refuse(code::FAILED, e))?;
    release(leases, key);
    Ok(VmRelease::Released { notes })
}

/// `VmRelease` once the unit was told to stop: see the module doc.
pub fn release_vm(h: &VmHost, key: &str) -> Result<VmRelease, AdminRefusal> {
    if !valid_fresh_key(key) {
        return Err(refuse(code::BAD_ARGS, "not a VM job key"));
    }
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
    let lease_path = h.state_dir.join(LEASE_FILE);
    let mut leases = read_leases_checked(&lease_path, &h.jail_base(), h.probe)?;
    let r = release_locked(h, &mut leases, key)?;
    if matches!(r, VmRelease::Released { .. }) {
        write_leases(&lease_path, &leases).map_err(|e| refuse(code::FAILED, format!("record the release: {e}")))?;
    }
    Ok(r)
}

/// At root start: release every lease whose VM is gone. Lines to log.
pub fn recover(h: &VmHost) -> Vec<String> {
    let _held = vm_lock().lock().unwrap_or_else(|e| e.into_inner());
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
    out
}

fn unit_of(key: &str) -> Result<String, AdminRefusal> {
    if !valid_fresh_key(key) {
        return Err(refuse(code::BAD_ARGS, "not a VM job key"));
    }
    Ok(format!("{VM_UNIT_PREFIX}{key}.service"))
}

/// Start the VMM unit: the plan's own systemd-run argv, nothing else.
fn spawn_vm_unit(p: &VmPlan) -> Result<(), String> {
    let prog = ["/usr/bin/systemd-run", "/bin/systemd-run"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .ok_or("systemd-run not found")?;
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

    fn with_vm_host<T>(&self, cfg: &MicroVmConfig, f: impl FnOnce(&VmHost) -> T) -> T {
        let h = VmHost {
            cfg,
            state_dir: &self.paths.state_dir,
            probe: &super::vmlease::SystemVmProbe,
            root_started_at: root_started_at(self.now()),
            ids: |u| u,
        };
        f(&h)
    }

    /// `VmStart`: only when Ready would say ready.
    pub(crate) fn vm_start(&self, op: &VmStartOp) -> Result<VmStarted, AdminRefusal> {
        let cfg = self.microvm_cfg()?;
        let ready = self.microvm_ready().ok_or_else(|| refuse(code::NOT_CONFIGURED, "no [microvm] in jobs.toml"))?;
        if !ready.ready {
            return Err(refuse(VM_NOT_READY, ready.why.unwrap_or_default()));
        }
        // Hashing a new image can take a while: outside the VM lock.
        let image = {
            let mut m = memo().lock().unwrap_or_else(|e| e.into_inner());
            super::vmimage::verify_image(&cfg.data_dir, &op.start.image, &cfg.image_keys, &cfg.grant_keys, &mut m)?
        };
        let now = self.now();
        let r = self.with_vm_host(&cfg, |h| start_vm(h, op, &image, now, &spawn_vm_unit));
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

    pub(crate) fn vm_stop(&self, key: &str) -> Result<Value, AdminRefusal> {
        self.microvm_cfg()?;
        let unit = unit_of(key)?;
        super::jobs::systemctl(&["stop", "--no-block", &unit]).map_err(|e| refuse(code::FAILED, e))?;
        Ok(json!({ "stopping": unit }))
    }

    /// `VmRelease`: never blocks (see the module doc).
    pub(crate) fn vm_release(&self, key: &str) -> Result<VmRelease, AdminRefusal> {
        let cfg = self.microvm_cfg()?;
        let unit = unit_of(key)?;
        let _ = super::jobs::systemctl(&["stop", "--no-block", &unit]);
        let _ = super::jobs::systemctl(&["reset-failed", &unit]);
        let r = self.with_vm_host(&cfg, |h| release_vm(h, key))?;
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
    let Ok(cfg) = e.microvm_cfg() else { return };
    for line in e.with_vm_host(&cfg, recover) {
        crate::nlog!("admin executor: {line}");
    }
}

// Linux only, like vmdisk's: they fill real jails.
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::admin::vm::{VmNetwork, VmSize};
    use crate::admin::vmgrant::{GrantKey, GRANT_REPLAYED};
    use crate::admin::vmimage::{FileHash, ImageManifest, GUEST_CMDLINE};
    use k2_node_proto::crypto::{sha256_hex, SigningKey};
    use std::cell::RefCell;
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

    /// The machine with no VM running: no units, no processes.
    #[derive(Default)]
    struct Quiet {
        live: RefCell<Vec<String>>,
    }

    impl VmProbe for Quiet {
        fn unit_live(&self, unit: &str) -> bool {
            self.live.borrow().iter().any(|u| u == unit)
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
        let top = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("k2-vmops-{tag}-{}", std::process::id()));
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
        let start = VmStart {
            key: format!("{id}-g1"),
            size: VmSize::S,
            image: VER.into(),
            network: VmNetwork::None,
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
        }
    }

    fn ok_spawn(_p: &VmPlan) -> Result<(), String> {
        Ok(())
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
        let s = start_vm(&h, &o, &f.image, NOW, &spawn).unwrap();
        assert_eq!(s.unit, format!("k2vm-{}-g1.service", key(1)));
        assert_eq!(s.new_caches, vec!["cache0".to_string()]);
        assert!(s.throwaway.is_empty());
        // The same grant again: refused, nothing made.
        assert_eq!(start_vm(&h, &o, &f.image, NOW, &ok_spawn).unwrap_err().code, GRANT_REPLAYED);
        // Released: the jail goes, the cache is root's again, the lease free.
        let r = release_vm(&h, &o.start.key).unwrap();
        assert!(matches!(r, VmRelease::Released { .. }), "{r:?}");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        assert_eq!(std::fs::metadata(cache(&f)).unwrap().nlink(), 1);
        // Again: nothing left to do.
        assert_eq!(release_vm(&h, &o.start.key).unwrap(), VmRelease::Released { notes: vec![] });
    }

    #[test]
    fn a_failed_unit_start_undoes_the_jail_and_the_lease_but_not_the_grant() {
        let f = fx("undo");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(2));
        let e = start_vm(&h, &o, &f.image, NOW, &|_p: &VmPlan| Err("refused".into())).unwrap_err();
        assert!(e.message.contains("refused"), "{e:?}");
        assert!(!f.cfg.data_dir.join("jail/firecracker").join(&o.start.key).exists());
        let leases = crate::admin::vmlease::read_leases(&f.state.join(LEASE_FILE)).unwrap();
        assert!(leases.live(&o.start.key).is_none());
        assert_eq!(std::fs::metadata(cache(&f)).unwrap().nlink(), 1);
        assert_eq!(start_vm(&h, &o, &f.image, NOW, &ok_spawn).unwrap_err().code, GRANT_REPLAYED);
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
                        start_vm(&h, &o, &f.image, NOW, &ok_spawn).map(|_| ()).map_err(|e| e.code)
                    })
                })
                .collect();
            let rs: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
            assert_eq!(rs.iter().filter(|r| r.is_ok()).count(), 1, "{rs:?}");
            assert!(rs.iter().any(|r| r.as_ref().err().map(String::as_str) == Some(GRANT_REPLAYED)), "{rs:?}");
            let q = Quiet::default();
            assert!(matches!(release_vm(&host(&f, &q), &o.start.key).unwrap(), VmRelease::Released { .. }));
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
                        start_vm(&h, &o, &f.image, NOW, &ok_spawn).unwrap()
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
                assert!(matches!(release_vm(&host(&f, &q), &format!("{k}-g1")).unwrap(), VmRelease::Released { .. }));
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
        start_vm(&h, &o, &f.image, NOW, &ok_spawn).unwrap();
        let unit = format!("k2vm-{}.service", o.start.key);
        q.live.borrow_mut().push(unit.clone());
        assert!(matches!(release_vm(&h, &o.start.key).unwrap(), VmRelease::Stopping { .. }));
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

    #[test]
    fn a_grown_cache_is_cut_back_at_release() {
        let f = fx("grow");
        let q = Quiet::default();
        let h = host(&f, &q);
        let o = op(&f, &key(5));
        start_vm(&h, &o, &f.image, NOW, &ok_spawn).unwrap();
        std::fs::OpenOptions::new().write(true).open(cache(&f)).unwrap().set_len(1 << 20).unwrap();
        let VmRelease::Released { notes } = release_vm(&h, &o.start.key).unwrap() else {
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
        assert_eq!(release_vm(&h, "4f2a9c1d0e7b4a55-g1").unwrap_err().code, code::BAD_ARGS);
        let mut v = serde_json::to_value(op(&f, &key(6))).unwrap();
        v["uid"] = json!(0);
        assert!(serde_json::from_value::<VmStartOp>(v).is_err());
    }
}
