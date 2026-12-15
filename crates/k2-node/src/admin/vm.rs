//! The `microvm` wall, root side: what the node asks for a pool job's VM
//! ([`VmStart`]) and the plan root builds from it ([`plan`]):
//! the Firecracker config, the jailer's argv, the systemd unit around it,
//! and the disks (prd-compute-pool-v1 §7.2; the Steward's design read,
//! 12-03). Pure: no I/O here, so every rule is unit- and golden-tested.
//! A plan needs a checked grant ([`super::vmgrant`]), a checked image
//! ([`super::vmimage`]) and leased ids ([`super::vmlease`]). The executor
//! op ([`super::jobs::JobOp`]) and the disk work come in later steps.
//!
//! Who decides what (the Steward's conditions):
//! - The node only **asks**: a job key, a size, an image version, the
//!   network, the account and workspace keys, cache names, a time limit,
//!   whether secrets follow. Every field is an enum or a bounded,
//!   charset-checked value ([`VmStart::check`]).
//! - **Root decides everything that makes the wall**: the uids (from its
//!   lease, [`VmUids`]), every path (under root's `data_dir`), the kernel,
//!   its command line and the disk images (from a [`VerifiedImage`] that
//!   only root's signature check makes), the jailer's argv, the unit's
//!   limits, the tap name and MAC, the rate limits.
//! - Root never parses guest bytes; nothing here sees any.

use std::path::{Path, PathBuf};

use k2_brand::PRODUCT_NAME;
use k2_node_proto::admin::{code, AdminRefusal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::vmgrant::VerifiedGrant;

/// Every VM unit's name starts with this (never a job unit's prefix).
pub const VM_UNIT_PREFIX: &str = "k2vm-";
/// The slice all VM units run in.
pub const VM_SLICE: &str = "k2vm.slice";
/// The frame worker's unit: `k2vmw-<key>.service` (step 8e2).
pub const WORKER_UNIT_PREFIX: &str = "k2vmw-";
/// The worker's launcher, by absolute path (the Steward's condition 1;
/// Ready checks its owner, folder and version).
pub const SETPRIV: &str = "/usr/bin/setpriv";
/// The jailer's `--id` limit (Firecracker: 1-64 of alphanumerics and `-`).
pub const JAIL_ID_MAX: usize = 64;
/// Time limits a VM job may ask for: 1 minute to 12 hours (PRD Q14).
pub const MAX_SECS_MIN: u64 = 60;
pub const MAX_SECS_MAX: u64 = 12 * 3600;
/// The unit outlives the guest's own limit by this much, then systemd
/// ends it whatever the guest does (PRD §7.2: `max_secs` + 60).
pub const RUNTIME_SLACK_SECS: u64 = 60;
/// Caches one job may attach.
pub const CACHES_MAX: usize = 4;
/// The image version's charset and length (`2026.12.03-1`).
pub const IMAGE_VER_MAX: usize = 32;
/// An account key: 1-64 of `a-z 0-9 -` (the pool home's id for the account).
pub const ACCOUNT_MAX: usize = 64;
/// Threads per VM unit: the VMM's vCPU threads plus its own few.
pub const VM_TASKS_MAX: u32 = 64;
/// The guest's vsock context id (the host side is always 2).
pub const GUEST_CID: u32 = 3;
/// The vsock port the guest dials for the job channel.
pub const JOB_PORT: u32 = 52;

/// The pool's sizes (PRD §5). Memory is never oversold; vCPUs are shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VmSize {
    S,
    M,
    L,
}

impl VmSize {
    pub fn vcpus(self) -> u32 {
        match self {
            VmSize::S => 2,
            VmSize::M => 4,
            VmSize::L => 8,
        }
    }
    pub fn mem_mib(self) -> u32 {
        self.vcpus() * 2048
    }
    pub fn scratch_gib(self) -> u32 {
        self.vcpus() * 10
    }
    /// Network bandwidth each way, in Mbit/s (PRD §7.4).
    pub fn net_mbit(self) -> u64 {
        50 * self.vcpus() as u64
    }
    /// Disk bandwidth, in MB/s, for every drive together.
    pub fn disk_mbyte(self) -> u64 {
        50 * self.vcpus() as u64
    }
    pub fn label(self) -> &'static str {
        match self {
            VmSize::S => "s",
            VmSize::M => "m",
            VmSize::L => "l",
        }
    }
}

/// The job's network: the pool's public-only default, or none at all (no
/// network device in the VM).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VmNetwork {
    Public,
    None,
}

/// What the node asks root for. Nothing in it is a path, a uid, a
/// command or a limit beyond the bounded values below.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmStart {
    /// The job's key (`<job_id>-g<generation>`): the unit, jail id and
    /// folder names derive from it.
    pub key: String,
    pub size: VmSize,
    /// An image version root has installed and verified.
    pub image: String,
    pub network: VmNetwork,
    /// The pool home's id for the account: its caches' folder.
    pub account: String,
    /// The workspace's cache key ([`k2_node_proto::cache::ws_key`]).
    pub ws_key: String,
    /// Cache names ([`k2_node_proto::cache::valid_name`]), at most
    /// [`CACHES_MAX`], no repeats.
    #[serde(default)]
    pub caches: Vec<String>,
    /// The job's time limit in seconds.
    pub max_secs: u64,
    /// A secrets frame follows on the job channel.
    #[serde(default)]
    pub secrets: bool,
}

fn bad(m: impl Into<String>) -> AdminRefusal {
    AdminRefusal::new(code::BAD_ARGS, m)
}

/// A jail id and unit key: 1-64 of `a-z A-Z 0-9 -`.
pub fn valid_vm_key(k: &str) -> bool {
    (1..=JAIL_ID_MAX).contains(&k.len()) && k.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

/// A pool job's key as the pool home mints it, fresh for every grant
/// (PRD §7.2, the Steward's ruling): exactly 32 lowercase hex (128 random
/// bits), `-g`, and a generation of 1-9 digits without a leading zero.
/// One use per grant rests on it, so root refuses any other shape.
pub fn valid_fresh_key(k: &str) -> bool {
    let Some((id, g)) = k.split_once("-g") else { return false };
    id.len() == 32
        && id.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        && (1..=9).contains(&g.len())
        && g.bytes().all(|c| c.is_ascii_digit())
        && !g.starts_with('0')
}

pub(crate) fn valid_image_ver(v: &str) -> bool {
    (1..=IMAGE_VER_MAX).contains(&v.len())
        && v.as_bytes()[0].is_ascii_digit()
        && v.bytes().all(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || c == b'.' || c == b'-')
        && !v.contains("..")
}

fn valid_account(a: &str) -> bool {
    (1..=ACCOUNT_MAX).contains(&a.len()) && a.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-') && !a.starts_with('-')
}

impl VmStart {
    /// Every bound, before root does anything with the ask.
    pub fn check(&self) -> Result<(), AdminRefusal> {
        if !valid_fresh_key(&self.key) {
            return Err(bad("vm key: 32 lowercase hex, -g and a generation"));
        }
        if !valid_image_ver(&self.image) {
            return Err(bad("image: not an image version"));
        }
        if !valid_account(&self.account) {
            return Err(bad("account: 1-64 of a-z 0-9 -"));
        }
        if !k2_node_proto::cache::valid_ws_key(&self.ws_key) {
            return Err(bad("ws_key: 16 hex digits"));
        }
        if self.caches.len() > CACHES_MAX {
            return Err(bad(format!("at most {CACHES_MAX} caches")));
        }
        for (i, c) in self.caches.iter().enumerate() {
            if !k2_node_proto::cache::valid_name(c) {
                return Err(bad("cache: not a cache name"));
            }
            if self.caches[..i].contains(c) {
                return Err(bad("cache: named twice"));
            }
        }
        if self.secrets && !self.caches.is_empty() {
            return Err(AdminRefusal::new(k2_node_proto::cache::codes::CACHE_WITH_SECRET, "a secret job keeps no cache"));
        }
        if !(MAX_SECS_MIN..=MAX_SECS_MAX).contains(&self.max_secs) {
            return Err(bad(format!("max_secs: {MAX_SECS_MIN}-{MAX_SECS_MAX}")));
        }
        Ok(())
    }
}

/// Root's `[microvm]` settings (root-owned `jobs.toml`). Absent: no
/// `microvm` wall on this node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MicroVmConfig {
    pub firecracker: PathBuf,
    pub jailer: PathBuf,
    /// Root-owned, on a filesystem with reflinks (XFS `reflink=1`): jails,
    /// caches and scratch templates live here.
    pub data_dir: PathBuf,
    /// Guest RAM is reserved with this much more for the VMM itself
    /// (`MemoryMax` = guest + this). Measured in the pilot (PRD §5).
    #[serde(default = "default_overhead_mib")]
    pub mem_overhead_mib: u32,
    /// The VMs' own id range ([`super::vmlease`]).
    #[serde(default)]
    pub ids: super::vmlease::VmIdRange,
    /// The pool home's grant keys ([`super::vmgrant`]): the current one
    /// and, during a rotation, the next. None pinned: no VM starts.
    #[serde(default)]
    pub grant_keys: Vec<super::vmgrant::GrantKey>,
    /// The image build's keys ([`super::vmimage`]): at most two, never a
    /// grant key. None pinned: no VM starts.
    #[serde(default)]
    pub image_keys: Vec<super::vmgrant::GrantKey>,
    /// This host's id as the pool home names it in grants. Empty: no VM
    /// starts.
    #[serde(default)]
    pub host: String,
    /// `[microvm.net]`: the VMs' network ([`super::vmnethost`]). Absent:
    /// VMs get network `none` only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<super::vmnethost::VmNetConfig>,
}

/// Overhead root accepts for the VMM beside guest RAM.
pub const OVERHEAD_MIB_MIN: u32 = 32;
pub const OVERHEAD_MIB_MAX: u32 = 1024;

impl MicroVmConfig {
    /// Absolute paths, a usable id range, a sane overhead.
    pub fn check(&self) -> Result<(), String> {
        for (what, p) in [("firecracker", &self.firecracker), ("jailer", &self.jailer), ("data_dir", &self.data_dir)] {
            if !p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
                return Err(format!("[microvm] {what}: an absolute path without .."));
            }
        }
        // It goes in a unit property as is (the worker's InaccessiblePaths=).
        if !self
            .data_dir
            .to_str()
            .is_some_and(|d| d.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b)))
        {
            return Err("[microvm] data_dir: only A-Z a-z 0-9 / . _ -".into());
        }
        if !(OVERHEAD_MIB_MIN..=OVERHEAD_MIB_MAX).contains(&self.mem_overhead_mib) {
            return Err(format!("[microvm] mem_overhead_mib: {OVERHEAD_MIB_MIN}-{OVERHEAD_MIB_MAX}"));
        }
        super::vmgrant::check_keys(&self.grant_keys).map_err(|e| format!("[microvm] {}", e.message))?;
        super::vmimage::check_image_keys(&self.image_keys, &self.grant_keys).map_err(|e| format!("[microvm] {}", e.message))?;
        if !self.host.is_empty() && !super::vmgrant::valid_host(&self.host) {
            return Err("[microvm] host: 1-128 of A-Z a-z 0-9 . _ : -".into());
        }
        self.ids.check().map_err(|e| e.message)
    }
}

/// What `Ready` says about the `microvm` wall. Absent from `Ready`: this
/// node has no `[microvm]` in root's `jobs.toml` (an older node ignores
/// the field, so it never asks for a VM).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadyMicroVm {
    /// A VM may start now: the config is usable, `/dev/kvm` is there and
    /// the clock is synced.
    pub ready: bool,
    pub kvm: bool,
    /// The kernel says the clock is synced (`adjtimex`; PRD §7.2 [K5-15]).
    /// The pool home places nothing on a host that says false.
    pub clock_synced: bool,
    pub sizes: Vec<VmSize>,
    /// The networks a VM may ask for here: `none`, and `public` only when
    /// [`super::vmnethost::net_ready`] holds (fail closed).
    pub networks: Vec<VmNetwork>,
    /// Why `public` isn't offered, when it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_why: Option<String>,
    /// The grant keys pinned here (PRD §7.2): the pool home signs with
    /// one of these or the host refuses.
    #[serde(default)]
    pub grant_kids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// [`ReadyMicroVm`] from root's config and what it sees. Pure.
/// `quota`: each VM's disks can be held to a project quota on `data_dir`
/// (the Steward's ruling on disk growth). Fail closed until it can.
/// `net`: may VMs get `public` ([`super::vmnethost::net_ready`])? Its
/// failure doesn't stop VMs with network `none`.
pub fn readiness(
    cfg: &MicroVmConfig,
    kvm: bool,
    clock: Result<bool, String>,
    quota: Result<(), String>,
    launcher: Result<(), String>,
    net: Result<(), String>,
) -> ReadyMicroVm {
    let mut why = Vec::new();
    if let Err(e) = cfg.check() {
        why.push(e);
    } else {
        if cfg.grant_keys.is_empty() {
            why.push("no grant key is pinned".to_string());
        }
        if cfg.image_keys.is_empty() {
            why.push("no image key is pinned".to_string());
        }
        if cfg.host.is_empty() {
            why.push("no host id".to_string());
        }
    }
    if let Err(e) = quota {
        why.push(format!("per-VM disk quota: {e}"));
    }
    if let Err(e) = launcher {
        why.push(format!("the frame worker's launcher: {e}"));
    }
    if !kvm {
        why.push("no /dev/kvm".to_string());
    }
    let clock_synced = match clock {
        Ok(true) => true,
        Ok(false) => {
            why.push("the clock is not synced".to_string());
            false
        }
        Err(e) => {
            why.push(format!("the clock: {e}"));
            false
        }
    };
    ReadyMicroVm {
        ready: why.is_empty(),
        kvm,
        clock_synced,
        sizes: vec![VmSize::S, VmSize::M, VmSize::L],
        networks: if net.is_ok() {
            vec![VmNetwork::None, VmNetwork::Public]
        } else {
            vec![VmNetwork::None]
        },
        net_why: net.err(),
        grant_kids: cfg.grant_keys.iter().map(|k| k.kid.clone()).collect(),
        why: (!why.is_empty()).then(|| why.join("; ")),
    }
}

/// The kernel's word on the clock: synced unless `adjtimex` reports
/// `TIME_ERROR` or `STA_UNSYNC` (chrony and timesyncd clear it once they
/// have synced). Read-only (`modes` 0).
#[cfg(target_os = "linux")]
pub fn clock_synced() -> Result<bool, String> {
    const TIME_ERROR: libc::c_int = 5;
    const STA_UNSYNC: libc::c_int = 0x0040;
    // SAFETY: a zeroed timex (modes 0: read only) we own, alive for the call.
    let mut t: libc::timex = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::adjtimex(&mut t) };
    if r < 0 {
        return Err(format!("adjtimex: {}", std::io::Error::last_os_error()));
    }
    Ok(r != TIME_ERROR && (t.status & STA_UNSYNC) == 0)
}

/// Not a pool host.
#[cfg(not(target_os = "linux"))]
pub fn clock_synced() -> Result<bool, String> {
    Ok(false)
}

fn default_overhead_mib() -> u32 {
    128
}

/// A file as root checked it: the disk work (8d) opens each image file
/// again by fd and refuses one whose identity moved.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
}

/// An image root has checked against our signed manifest: the only way
/// to name a kernel, its command line and the disks. Made only by
/// [`super::vmimage::verify_image`]; the plan can't be handed a path from
/// anywhere else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedImage {
    ver: String,
    kernel: PathBuf,
    rootfs: PathBuf,
    toolchain: PathBuf,
    cmdline: String,
    /// Kernel, rootfs, toolchain.
    ids: [FileId; 3],
}

impl VerifiedImage {
    /// For root's manifest check only (and tests).
    pub(crate) fn from_checked_manifest(ver: &str, dir: &Path, cmdline: &str, ids: [FileId; 3]) -> Self {
        VerifiedImage {
            ver: ver.to_string(),
            kernel: dir.join(super::vmimage::KERNEL_FILE),
            rootfs: dir.join(super::vmimage::ROOTFS_FILE),
            toolchain: dir.join(super::vmimage::TOOLCHAIN_FILE),
            cmdline: cmdline.to_string(),
            ids,
        }
    }
    pub fn ver(&self) -> &str {
        &self.ver
    }
    pub fn cmdline(&self) -> &str {
        &self.cmdline
    }
    pub fn kernel(&self) -> &Path {
        &self.kernel
    }
    pub fn rootfs(&self) -> &Path {
        &self.rootfs
    }
    pub fn toolchain(&self) -> &Path {
        &self.toolchain
    }
    /// Kernel, rootfs, toolchain, as root hashed them.
    pub fn file_ids(&self) -> [FileId; 3] {
        self.ids
    }
}

/// The uids root leased for this VM (Steward: two, never shared): the VMM
/// runs as `vmm`, the frame worker as `worker`; both in `gid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmUids {
    pub vmm: u32,
    pub worker: u32,
    pub gid: u32,
}

/// One disk: where root makes it (a reflink copy) and its name inside the
/// jail, as the guest sees it in order (`vda`, `vdb`, ...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskPlan {
    pub drive_id: String,
    /// What root copies from (an image file, a scratch template, the
    /// account's cache image).
    pub source: PathBuf,
    /// The file name inside the jail's root.
    pub jail_name: String,
    pub read_only: bool,
    /// The copy is the account's cache itself (kept after the job), not a
    /// throwaway.
    pub keep: bool,
}

/// Everything root needs to start the VM.
#[derive(Debug, Clone, PartialEq)]
pub struct VmPlan {
    pub unit: String,
    /// `<data_dir>/jail/firecracker/<key>/root`, where the jailer chroots.
    pub jail_root: PathBuf,
    pub disks: Vec<DiskPlan>,
    pub tap: Option<String>,
    pub mac: Option<String>,
    /// Firecracker's `--config-file`, written as `vm.json` in the jail.
    pub vm_config: Value,
    /// The whole command root runs: systemd-run, then the jailer.
    pub argv: Vec<String>,
    /// The unit's `RuntimeMaxSec` (the worker's unit gets the same).
    pub runtime_secs: u64,
}

/// The tap device for a key: `k2v` and 12 hex digits of its hash (Linux
/// allows 15 characters).
pub fn tap_name(key: &str) -> String {
    let h = k2_node_proto::crypto::sha256_hex(format!("k2-vm-tap-v1\0{key}").as_bytes());
    format!("k2v{}", &h[..12])
}

/// A locally administered, unicast MAC from the key's hash.
pub fn guest_mac(key: &str) -> String {
    let h = k2_node_proto::crypto::sha256_hex(format!("k2-vm-mac-v1\0{key}").as_bytes());
    format!("06:{}:{}:{}:{}:{}", &h[0..2], &h[2..4], &h[4..6], &h[6..8], &h[8..10])
}

fn limiter(mbyte_per_sec: u64) -> Value {
    // Firecracker's token bucket: `size` bytes, refilled every
    // `refill_time` ms. 100 ms buckets.
    json!({ "bandwidth": { "size": mbyte_per_sec * 1_000_000 / 10, "refill_time": 100 } })
}

/// The plan for a granted ask ([`super::vmgrant::verify_grant`] makes the
/// only [`VerifiedGrant`]). Refuses what [`VmStart::check`] refuses, and an
/// image other than the one root verified.
pub fn plan(g: &VerifiedGrant, cfg: &MicroVmConfig, image: &VerifiedImage, uids: VmUids) -> Result<VmPlan, AdminRefusal> {
    let s = g.start();
    s.check()?;
    if image.ver != s.image {
        return Err(bad("image: not the verified image"));
    }
    let size = s.size;
    let unit = format!("{VM_UNIT_PREFIX}{}.service", s.key);
    let jail_base = cfg.data_dir.join("jail");
    let jail_root = jail_base.join("firecracker").join(&s.key).join("root");

    let mut disks = vec![
        DiskPlan {
            drive_id: "rootfs".into(),
            source: image.rootfs.clone(),
            jail_name: "rootfs.ext4".into(),
            read_only: false,
            keep: false,
        },
        DiskPlan {
            drive_id: "toolchain".into(),
            source: image.toolchain.clone(),
            jail_name: "toolchain.ext4".into(),
            read_only: true,
            keep: false,
        },
        DiskPlan {
            drive_id: "scratch".into(),
            source: cfg.data_dir.join("templates").join(format!("scratch-{}.ext4", size.label())),
            jail_name: "scratch.ext4".into(),
            read_only: false,
            keep: false,
        },
    ];
    for (i, c) in s.caches.iter().enumerate() {
        disks.push(DiskPlan {
            drive_id: format!("cache{i}"),
            source: cfg.data_dir.join("caches").join(&s.account).join(&s.ws_key).join(format!("{c}.ext4")),
            jail_name: format!("cache{i}.ext4"),
            read_only: false,
            keep: true,
        });
    }

    // Every drive shares the size's disk bandwidth.
    let per_drive = (size.disk_mbyte() / disks.len() as u64).max(1);
    let drives: Vec<Value> = disks
        .iter()
        .map(|d| {
            json!({
                "drive_id": d.drive_id,
                "path_on_host": d.jail_name,
                "is_root_device": d.drive_id == "rootfs",
                "is_read_only": d.read_only,
                "rate_limiter": limiter(per_drive),
            })
        })
        .collect();

    let (tap, mac) = match s.network {
        VmNetwork::Public => (Some(tap_name(&s.key)), Some(guest_mac(&s.key))),
        VmNetwork::None => (None, None),
    };
    let mut vm_config = json!({
        "boot-source": { "kernel_image_path": "vmlinux", "boot_args": image.cmdline },
        "drives": drives,
        "machine-config": { "vcpu_count": size.vcpus(), "mem_size_mib": size.mem_mib(), "smt": false },
        "vsock": { "guest_cid": GUEST_CID, "uds_path": "v.sock" },
    });
    if let (Some(t), Some(m)) = (&tap, &mac) {
        let bw = size.net_mbit() / 8; // MB/s
        vm_config["network-interfaces"] = json!([{
            "iface_id": "eth0",
            "host_dev_name": t,
            "guest_mac": m,
            "rx_rate_limiter": limiter(bw),
            "tx_rate_limiter": limiter(bw),
        }]);
    }

    let mem_max = (size.mem_mib() as u64 + cfg.mem_overhead_mib as u64) * 1024 * 1024;
    let runtime = s.max_secs + RUNTIME_SLACK_SECS;
    let description = format!("{PRODUCT_NAME} compute VM {}", s.key);
    let mut argv: Vec<String> = vec![
        "systemd-run".into(),
        format!("--unit={unit}"),
        format!("--description={description}"),
        "--quiet".into(),
        format!("--slice={VM_SLICE}"),
    ];
    for p in [
        "RemainAfterExit=yes".to_string(),
        "KillMode=control-group".into(),
        "OOMPolicy=stop".into(),
        "Delegate=yes".into(),
        format!("MemoryMax={mem_max}"),
        "MemorySwapMax=0".into(),
        format!("CPUWeight={}", (size.vcpus() as u64 * 100).clamp(1, 10_000)),
        format!("TasksMax={VM_TASKS_MAX}"),
        format!("RuntimeMaxSec={runtime}"),
        // The serial console and the VMM's own output go nowhere (T10).
        "StandardOutput=null".into(),
        "StandardError=null".into(),
        "LimitCORE=0".into(),
    ] {
        argv.push("-p".into());
        argv.push(p);
    }
    argv.extend([
        cfg.jailer.display().to_string(),
        "--id".into(),
        s.key.clone(),
        "--exec-file".into(),
        cfg.firecracker.display().to_string(),
        "--uid".into(),
        uids.vmm.to_string(),
        "--gid".into(),
        uids.gid.to_string(),
        "--chroot-base-dir".into(),
        jail_base.display().to_string(),
        "--cgroup-version".into(),
        "2".into(),
        "--parent-cgroup".into(),
        format!("{VM_SLICE}/{unit}"),
        "--new-pid-ns".into(),
        "--".into(),
        "--config-file".into(),
        "vm.json".into(),
        "--no-api".into(),
    ]);

    Ok(VmPlan {
        unit,
        jail_root,
        disks,
        tap,
        mac,
        vm_config,
        argv,
        runtime_secs: runtime,
    })
}

/// The frame worker's unit (step 8e2; the Steward's rulings of 12-03,
/// launch C): `systemd-run --pipe`, so the worker gets root's two streams
/// as fds 0 and 1 and root's stderr (the journal) as fd 2. The unit starts
/// as root only for `setpriv`, which drops to the lease's worker uid and
/// the VM's gid, empties every capability set and execs exactly
/// `<binary> vm-worker <uid> <gid>`; the worker then checks all of that
/// itself ([`crate::vmworker`]). It lives and dies with the VM's unit
/// (`Requisite=`, `PartOf=`) and never outlasts its runtime. Root's
/// `data_dir` is out of its sight (`InaccessiblePaths=`): the VM's disks
/// are `root:<gid>` 0660, and the worker is in that group (step 8e3).
pub fn worker_argv(key: &str, uids: VmUids, runtime_secs: u64, binary: &Path, data_dir: &Path) -> Vec<String> {
    let vm_unit = format!("{VM_UNIT_PREFIX}{key}.service");
    let description = format!("{PRODUCT_NAME} VM frame worker {key}");
    let mut argv: Vec<String> = vec![
        "systemd-run".into(),
        format!("--unit={WORKER_UNIT_PREFIX}{key}.service"),
        format!("--description={description}"),
        "--quiet".into(),
        "--pipe".into(),
        "--collect".into(),
        format!("--slice={VM_SLICE}"),
    ];
    for p in [
        // Started only while the VM's unit runs; stopped with it.
        format!("Requisite={vm_unit}"),
        format!("After={vm_unit}"),
        format!("PartOf={vm_unit}"),
        format!("RuntimeMaxSec={runtime_secs}"),
        "KillMode=control-group".into(),
        // setpriv's three, gone after it (CapBnd 0 in the worker).
        "NoNewPrivileges=yes".into(),
        "CapabilityBoundingSet=CAP_SETUID CAP_SETGID CAP_SETPCAP".into(),
        "AmbientCapabilities=".into(),
        "SecureBits=noroot-locked".into(),
        "RestrictSUIDSGID=yes".into(),
        // The environment: one name left (vmworker::ENV_ALLOWED).
        "SetLoginEnvironment=no".into(),
        "MemoryPressureWatch=off".into(),
        "UnsetEnvironment=PATH LANG INVOCATION_ID SYSTEMD_EXEC_PID JOURNAL_STREAM USER LOGNAME HOME SHELL".into(),
        // `none` isn't taken for a transient unit (systemd 255); the
        // worker's own filter has no socket call at all.
        "RestrictAddressFamilies=AF_UNIX".into(),
        "SystemCallArchitectures=native".into(),
        // @system-service for setpriv; `seccomp` so the worker can
        // install its own, narrower filter.
        "SystemCallFilter=@system-service seccomp".into(),
        "SystemCallErrorNumber=EPERM".into(),
        "LockPersonality=yes".into(),
        "MemoryDenyWriteExecute=yes".into(),
        "RestrictNamespaces=yes".into(),
        "RestrictRealtime=yes".into(),
        "ProtectKernelTunables=yes".into(),
        "ProtectKernelModules=yes".into(),
        "ProtectKernelLogs=yes".into(),
        "ProtectClock=yes".into(),
        "ProtectHostname=yes".into(),
        "ProtectControlGroups=yes".into(),
        "ProtectSystem=strict".into(),
        "ProtectHome=yes".into(),
        // The VM's disks are its group's to write: not the worker's to see.
        format!("InaccessiblePaths={}", data_dir.display()),
        "PrivateTmp=yes".into(),
        "PrivateDevices=yes".into(),
        "PrivateNetwork=yes".into(),
        "PrivateIPC=yes".into(),
        "IPAddressDeny=any".into(),
        "DevicePolicy=closed".into(),
        "ProtectProc=invisible".into(),
        "ProcSubset=pid".into(),
        "UMask=0077".into(),
        "MemoryMax=64M".into(),
        "MemorySwapMax=0".into(),
        "TasksMax=4".into(),
        "LimitNOFILE=16".into(),
        "LimitCORE=0".into(),
    ] {
        argv.push("-p".into());
        argv.push(p);
    }
    argv.extend([
        SETPRIV.to_string(),
        format!("--reuid={}", uids.worker),
        format!("--regid={}", uids.gid),
        format!("--groups={}", uids.gid),
        "--inh-caps=-all".into(),
        "--bounding-set=-all".into(),
        "--".into(),
        binary.display().to_string(),
        "vm-worker".into(),
        uids.worker.to_string(),
        uids.gid.to_string(),
    ]);
    argv
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> MicroVmConfig {
        MicroVmConfig {
            firecracker: "/usr/local/libexec/k2-vm/firecracker".into(),
            jailer: "/usr/local/libexec/k2-vm/jailer".into(),
            data_dir: "/srv/k2-vm".into(),
            mem_overhead_mib: 128,
            ids: Default::default(),
            grant_keys: vec![super::super::vmgrant::GrantKey {
                kid: "g1".into(),
                public_key: k2_node_proto::crypto::SigningKey::generate().unwrap().spki_pem(),
            }],
            image_keys: vec![super::super::vmgrant::GrantKey {
                kid: "i1".into(),
                public_key: k2_node_proto::crypto::SigningKey::generate().unwrap().spki_pem(),
            }],
            host: "pool-host-1".into(),
            net: None,
        }
    }

    fn no_net() -> Result<(), String> {
        Err("no [microvm.net]".into())
    }

    fn granted(s: VmStart) -> VerifiedGrant {
        VerifiedGrant::for_test(s)
    }

    #[test]
    fn ready_says_why_not() {
        let ok = readiness(&cfg(), true, Ok(true), Ok(()), Ok(()), no_net());
        assert!(ok.ready && ok.why.is_none(), "{ok:?}");
        assert_eq!(ok.networks, vec![VmNetwork::None], "public waits for [microvm.net] and its checks");
        assert_eq!(ok.net_why.as_deref(), Some("no [microvm.net]"));
        let public = readiness(&cfg(), true, Ok(true), Ok(()), Ok(()), Ok(()));
        assert_eq!((public.networks, public.net_why), (vec![VmNetwork::None, VmNetwork::Public], None));
        assert_eq!(ok.grant_kids, vec!["g1".to_string()]);
        // An older pool home's Ready without the field still parses.
        let mut v = serde_json::to_value(&ok).unwrap();
        v.as_object_mut().unwrap().remove("grant_kids");
        assert!(serde_json::from_value::<ReadyMicroVm>(v).unwrap().grant_kids.is_empty());
        let no_clock = readiness(&cfg(), true, Ok(false), Ok(()), Ok(()), no_net());
        assert!(!no_clock.ready && !no_clock.clock_synced);
        assert!(no_clock.why.unwrap().contains("clock"));
        let no_kvm = readiness(&cfg(), false, Err("adjtimex: x".into()), Ok(()), Ok(()), no_net());
        assert!(!no_kvm.ready);
        let w = no_kvm.why.unwrap();
        assert!(w.contains("/dev/kvm") && w.contains("adjtimex"), "{w}");
        let bad = MicroVmConfig {
            data_dir: "srv/rel".into(),
            ..cfg()
        };
        assert!(!readiness(&bad, true, Ok(true), Ok(()), Ok(()), no_net()).ready);
        let bad = MicroVmConfig {
            jailer: "/usr/../tmp/jailer".into(),
            ..cfg()
        };
        assert!(!readiness(&bad, true, Ok(true), Ok(()), Ok(()), no_net()).ready);
        let bad = MicroVmConfig { mem_overhead_mib: 0, ..cfg() };
        assert!(!readiness(&bad, true, Ok(true), Ok(()), Ok(()), no_net()).ready);
        let bad = MicroVmConfig {
            ids: super::super::vmlease::VmIdRange { first: 1000, slots: 4 },
            ..cfg()
        };
        assert!(readiness(&bad, true, Ok(true), Ok(()), Ok(()), no_net()).why.unwrap().contains("ids"));
        // No grant key pinned: nothing could verify a grant, so not ready.
        let none = MicroVmConfig { grant_keys: vec![], ..cfg() };
        assert!(readiness(&none, true, Ok(true), Ok(()), Ok(()), no_net()).why.unwrap().contains("grant key"));
        let junk = MicroVmConfig {
            grant_keys: vec![super::super::vmgrant::GrantKey {
                kid: "G1".into(),
                public_key: "x".into(),
            }],
            ..cfg()
        };
        assert!(readiness(&junk, true, Ok(true), Ok(()), Ok(()), no_net()).why.unwrap().contains("grant key"));
        let none = MicroVmConfig { image_keys: vec![], ..cfg() };
        assert!(readiness(&none, true, Ok(true), Ok(()), Ok(()), no_net()).why.unwrap().contains("image key"));
        let shared = MicroVmConfig {
            image_keys: vec![super::super::vmgrant::GrantKey {
                kid: "i1".into(),
                ..cfg().grant_keys[0].clone()
            }],
            ..cfg()
        };
        let c = MicroVmConfig {
            grant_keys: shared
                .image_keys
                .iter()
                .map(|k| super::super::vmgrant::GrantKey { kid: "g1".into(), ..k.clone() })
                .collect(),
            ..shared
        };
        assert!(readiness(&c, true, Ok(true), Ok(()), Ok(()), no_net())
            .why
            .unwrap()
            .contains("also a grant key"));
        let no_host = MicroVmConfig { host: String::new(), ..cfg() };
        assert!(readiness(&no_host, true, Ok(true), Ok(()), Ok(()), no_net()).why.unwrap().contains("host id"));
        // No per-VM quota on the data volume: never ready (fail closed).
        let no_quota = readiness(&cfg(), true, Ok(true), Err("data_dir is not mounted with prjquota".into()), Ok(()), Ok(()));
        assert!(!no_quota.ready && no_quota.why.unwrap().contains("prjquota"));
        // No data volume at all: Status says so plainly.
        let gone = readiness(
            &cfg(),
            true,
            Ok(true),
            Err(format!("{}: /srv/k2-vm is not there", super::super::vmquota::NOT_MOUNTED)),
            Ok(()),
            Ok(()),
        );
        assert!(!gone.ready && gone.why.unwrap().contains("VM data volume not mounted"));
        // setpriv not root's, or too old: never ready.
        let no_launcher = readiness(&cfg(), true, Ok(true), Ok(()), Err("/usr/bin is group-writable".into()), Ok(()));
        assert!(!no_launcher.ready && no_launcher.why.unwrap().contains("launcher: /usr/bin is group-writable"));
    }

    #[test]
    fn jobs_toml_carries_microvm_strictly() {
        let t = r#"
job_user = "k2job"

[microvm]
firecracker = "/usr/local/libexec/k2-vm/firecracker"
jailer = "/usr/local/libexec/k2-vm/jailer"
data_dir = "/srv/k2-vm"
"#;
        let f: super::super::jobs::JobsFile = toml::from_str(t).unwrap();
        let m = f.microvm.unwrap();
        assert_eq!((m.mem_overhead_mib, m.ids), (128, super::super::vmlease::VmIdRange::default()));
        assert!(m.check().is_ok());
        let with_ids = format!("{t}ids = {{ first = 1500000000, slots = 10 }}\n");
        let f: super::super::jobs::JobsFile = toml::from_str(&with_ids).unwrap();
        assert_eq!(f.microvm.unwrap().ids.first, 1_500_000_000);
        assert!(
            toml::from_str::<super::super::jobs::JobsFile>(&format!("{t}uid = 0\n")).is_err(),
            "unknown keys refused"
        );
        let k = k2_node_proto::crypto::SigningKey::generate().unwrap().spki_pem();
        let with_keys = format!("{t}\n[[microvm.image_keys]]\nkid = \"i1\"\npublic_key = '''\n{k}'''\n");
        let f: super::super::jobs::JobsFile = toml::from_str(&with_keys).unwrap();
        let m = f.microvm.unwrap();
        assert_eq!(m.image_keys[0].kid, "i1");
        assert!(m.check().is_ok());
        let with_net =
            format!("{t}\n[microvm.net]\nuplink = \"eno1\"\nvm_range = \"10.213.0.0/16\"\ninfra = [\"198.51.100.10\"]\npool_home = [\"198.51.100.10\"]\n");
        let f: super::super::jobs::JobsFile = toml::from_str(&with_net).unwrap();
        let n = f.microvm.unwrap().net.unwrap();
        assert_eq!((n.uplink.as_str(), n.max_flows), ("eno1", 4096));
        // Without the section, a jobs.toml is what it was.
        let plain: super::super::jobs::JobsFile = toml::from_str("job_user = \"k2job\"\n").unwrap();
        assert!(plain.microvm.is_none());
        assert!(!toml::to_string(&plain).unwrap().contains("microvm"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_clock_can_be_read() {
        // Synced or not depends on the machine. Root's executor reads it;
        // under a sandbox with `ProtectClock=yes` (a compute job's unit)
        // even reading is EPERM, and that error keeps VMs off (fail
        // closed: `readiness` says not ready).
        match clock_synced() {
            Ok(_) => {}
            Err(e) => {
                assert!(e.contains("Operation not permitted"), "{e}");
                assert!(!readiness(&cfg(), true, Err(e), Ok(()), Ok(()), no_net()).ready);
            }
        }
    }

    fn image() -> VerifiedImage {
        VerifiedImage::from_checked_manifest(
            "2026.12.03-1",
            Path::new("/srv/k2-vm/images/2026.12.03-1"),
            super::super::vmimage::GUEST_CMDLINE,
            Default::default(),
        )
    }

    fn uids() -> VmUids {
        VmUids {
            vmm: 610_001,
            worker: 610_002,
            gid: 610_000,
        }
    }

    fn start() -> VmStart {
        VmStart {
            key: "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1".into(),
            size: VmSize::M,
            image: "2026.12.03-1".into(),
            network: VmNetwork::Public,
            account: "acct-42".into(),
            ws_key: "0123456789abcdef".into(),
            caches: vec!["cargo".into()],
            max_secs: 7200,
            secrets: false,
        }
    }

    /// `tests/golden/<name>`, brand k2's words; another brand's copy, where
    /// its words differ, is `tests/golden/<brand id>/<name>` (brand k5:
    /// the product's name in the unit's description).
    fn golden(name: &str) -> String {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
        let brand = dir.join(k2_brand::BRAND_ID).join(name);
        let p = if k2_brand::BRAND_ID != "k2" && brand.exists() { brand } else { dir.join(name) };
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("read golden {}: {e}", p.display()))
    }

    fn render(p: &VmPlan) -> String {
        let mut out = String::new();
        out.push_str("# argv\n");
        for a in &p.argv {
            out.push_str(a);
            out.push('\n');
        }
        out.push_str("# disks\n");
        for d in &p.disks {
            out.push_str(&format!(
                "{} {} -> {} ro={} keep={}\n",
                d.drive_id,
                d.source.display(),
                d.jail_name,
                d.read_only,
                d.keep
            ));
        }
        out.push_str(&format!(
            "# jail_root {}\n# tap {:?} mac {:?}\n# vm.json\n",
            p.jail_root.display(),
            p.tap,
            p.mac
        ));
        out.push_str(&serde_json::to_string_pretty(&p.vm_config).unwrap());
        out.push('\n');
        out
    }

    /// Set `K2_VM_GOLDEN_PRINT=1` to print what the goldens should hold.
    fn check_golden(name: &str, p: &VmPlan) {
        let got = render(p);
        if std::env::var_os("K2_VM_GOLDEN_PRINT").is_some() {
            println!("===== {name}\n{got}===== end");
            return;
        }
        assert_eq!(got, golden(name), "golden {name}");
    }

    #[test]
    fn the_worker_unit_matches_its_golden() {
        let p = plan(&granted(start()), &cfg(), &image(), uids()).unwrap();
        let argv = worker_argv(&start().key, uids(), p.runtime_secs, Path::new("/usr/local/libexec/k2-node"), &cfg().data_dir);
        let got = format!("# argv\n{}\n", argv.join("\n"));
        if std::env::var_os("K2_VM_GOLDEN_PRINT").is_some() {
            println!("===== vm-worker-unit.txt\n{got}===== end");
            return;
        }
        assert_eq!(got, golden("vm-worker-unit.txt"));
        // The fixed tail: setpriv by absolute path, then exactly the
        // worker's argv with the lease's ids (the worker compares them).
        let tail = &argv[argv.iter().position(|a| a == SETPRIV).unwrap()..];
        assert_eq!(
            tail,
            [
                "/usr/bin/setpriv",
                "--reuid=610002",
                "--regid=610000",
                "--groups=610000",
                "--inh-caps=-all",
                "--bounding-set=-all",
                "--",
                "/usr/local/libexec/k2-node",
                "vm-worker",
                "610002",
                "610000"
            ]
        );
        assert!(argv.contains(&format!("RuntimeMaxSec={}", p.runtime_secs)), "the VM's runtime");
        assert!(argv.contains(&format!("Requisite={}", p.unit)) && argv.contains(&format!("PartOf={}", p.unit)));
    }

    #[test]
    fn plans_match_goldens() {
        check_golden("vm-plan-m-public.txt", &plan(&granted(start()), &cfg(), &image(), uids()).unwrap());
        let s = VmStart {
            size: VmSize::S,
            network: VmNetwork::None,
            caches: vec![],
            secrets: true,
            max_secs: 60,
            ..start()
        };
        check_golden("vm-plan-s-none-secret.txt", &plan(&granted(s), &cfg(), &image(), uids()).unwrap());
    }

    #[test]
    fn sizes_follow_the_prd() {
        assert_eq!((VmSize::S.vcpus(), VmSize::S.mem_mib(), VmSize::S.scratch_gib()), (2, 4096, 20));
        assert_eq!((VmSize::M.vcpus(), VmSize::M.mem_mib(), VmSize::M.scratch_gib()), (4, 8192, 40));
        assert_eq!((VmSize::L.vcpus(), VmSize::L.mem_mib(), VmSize::L.scratch_gib()), (8, 16384, 80));
        assert_eq!(VmSize::M.net_mbit(), 200);
        let p = plan(&granted(start()), &cfg(), &image(), uids()).unwrap();
        assert!(p.argv.contains(&format!("MemoryMax={}", (8192u64 + 128) << 20)));
        // 0.47.6: a job unit throttles at MemoryHigh; a VM doesn't (its
        // guest's RAM is the VMM's anonymous memory: nothing to reclaim).
        assert!(!p.argv.iter().any(|a| a.starts_with("MemoryHigh")), "{:?}", p.argv);
    }

    #[test]
    fn the_ask_is_bounded() {
        let ok = start();
        assert_eq!(ok.check(), Ok(()));
        let cases: Vec<(&str, VmStart)> = vec![
            ("key empty", VmStart { key: String::new(), ..start() }),
            ("key slash", VmStart { key: "a/b".into(), ..start() }),
            ("key dots", VmStart { key: "..".into(), ..start() }),
            ("key underscore (jailer refuses it)", VmStart { key: "a_b".into(), ..start() }),
            (
                "key long",
                VmStart {
                    key: "a".repeat(JAIL_ID_MAX + 1),
                    ..start()
                },
            ),
            (
                "image path",
                VmStart {
                    image: "../../etc".into(),
                    ..start()
                },
            ),
            (
                "image slash",
                VmStart {
                    image: "2026/x".into(),
                    ..start()
                },
            ),
            (
                "image letter first",
                VmStart {
                    image: "latest".into(),
                    ..start()
                },
            ),
            (
                "account upper",
                VmStart {
                    account: "Acct".into(),
                    ..start()
                },
            ),
            (
                "account slash",
                VmStart {
                    account: "a/b".into(),
                    ..start()
                },
            ),
            (
                "account dots",
                VmStart {
                    account: "..".into(),
                    ..start()
                },
            ),
            (
                "ws_key short",
                VmStart {
                    ws_key: "0123".into(),
                    ..start()
                },
            ),
            (
                "ws_key upper",
                VmStart {
                    ws_key: "0123456789ABCDEF".into(),
                    ..start()
                },
            ),
            (
                "cache dotdot",
                VmStart {
                    caches: vec!["..".into()],
                    ..start()
                },
            ),
            (
                "cache slash",
                VmStart {
                    caches: vec!["a/b".into()],
                    ..start()
                },
            ),
            (
                "cache twice",
                VmStart {
                    caches: vec!["a".into(), "a".into()],
                    ..start()
                },
            ),
            (
                "too many caches",
                VmStart {
                    caches: (0..5).map(|i| format!("c{i}")).collect(),
                    ..start()
                },
            ),
            ("cache with secrets", VmStart { secrets: true, ..start() }),
            ("time too short", VmStart { max_secs: 59, ..start() }),
            (
                "time too long",
                VmStart {
                    max_secs: MAX_SECS_MAX + 1,
                    ..start()
                },
            ),
        ];
        for (what, s) in cases {
            assert!(s.check().is_err(), "{what}");
            assert!(plan(&granted(s), &cfg(), &image(), uids()).is_err(), "{what}");
        }
    }

    #[test]
    fn only_a_fresh_128_bit_key_is_taken() {
        assert!(valid_fresh_key("4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1"));
        assert!(valid_fresh_key("00000000000000000000000000000000-g123456789"));
        for k in [
            "4f2a9c1d0e7b4a55-g1",                    // 64 bits
            "4F2A9C1D0E7B4A55C3D8E9F0A1B2C3D4-g1",    // upper case
            "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4",       // no generation
            "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g0",    // generation 0
            "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g01",   // leading zero
            "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1x",   // trailing junk
            "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3dz-g1",    // not hex
            "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4e-g1",   // 33 hex
            "t1-4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1", // a tenant job key
            "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1234567890",
        ] {
            assert!(!valid_fresh_key(k), "{k}");
            assert!(VmStart { key: k.into(), ..start() }.check().is_err(), "{k}");
        }
    }

    #[test]
    fn unknown_fields_and_sizes_are_refused_by_the_parser() {
        let mut v = serde_json::to_value(start()).unwrap();
        v["uid"] = json!(0);
        assert!(serde_json::from_value::<VmStart>(v).is_err());
        let mut v = serde_json::to_value(start()).unwrap();
        v["size"] = json!("xl");
        assert!(serde_json::from_value::<VmStart>(v).is_err());
        let mut v = serde_json::to_value(start()).unwrap();
        v["network"] = json!("on");
        assert!(serde_json::from_value::<VmStart>(v).is_err());
    }

    #[test]
    fn only_the_verified_image_is_used() {
        let s = VmStart {
            image: "2026.12.04-1".into(),
            ..start()
        };
        assert!(s.check().is_ok());
        assert!(plan(&granted(s), &cfg(), &image(), uids()).is_err());
    }

    #[test]
    fn every_path_stays_under_roots_dirs() {
        let p = plan(&granted(start()), &cfg(), &image(), uids()).unwrap();
        assert!(p.jail_root.starts_with("/srv/k2-vm/jail/firecracker/4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1"));
        for d in &p.disks {
            assert!(d.source.starts_with("/srv/k2-vm/"), "{}", d.source.display());
            assert!(!d.jail_name.contains('/'));
        }
        let cache = p.disks.iter().find(|d| d.keep).unwrap();
        assert_eq!(cache.source, Path::new("/srv/k2-vm/caches/acct-42/0123456789abcdef/cargo.ext4"));
    }

    #[test]
    fn the_jailer_gets_roots_values_and_the_vmm_never_runs_as_root() {
        let p = plan(&granted(start()), &cfg(), &image(), uids()).unwrap();
        let a = &p.argv;
        let after = |flag: &str| a[a.iter().position(|x| x == flag).unwrap() + 1].clone();
        assert_eq!(after("--uid"), "610001");
        assert_eq!(after("--gid"), "610000");
        assert_ne!(after("--uid"), "0");
        assert_eq!(after("--id"), "4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1");
        assert_eq!(after("--exec-file"), "/usr/local/libexec/k2-vm/firecracker");
        assert_eq!(after("--parent-cgroup"), "k2vm.slice/k2vm-4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1.service");
        // The worker's uid is never the VMM's (Steward, 12-03).
        assert_ne!(uids().vmm, uids().worker);
        // No API socket: the VM is configured once, from root's file.
        assert!(a.iter().any(|x| x == "--no-api"));
        assert!(!a.iter().any(|x| x.contains("api-sock")));
    }

    #[test]
    fn network_none_has_no_device_and_public_has_its_limits() {
        let none = plan(
            &granted(VmStart {
                network: VmNetwork::None,
                ..start()
            }),
            &cfg(),
            &image(),
            uids(),
        )
        .unwrap();
        assert!(none.vm_config.get("network-interfaces").is_none());
        assert_eq!((none.tap, none.mac), (None, None));
        let p = plan(&granted(start()), &cfg(), &image(), uids()).unwrap();
        let nic = &p.vm_config["network-interfaces"][0];
        assert_eq!(nic["host_dev_name"], json!(p.tap.clone().unwrap()));
        assert!(nic["rx_rate_limiter"]["bandwidth"]["size"].as_u64().unwrap() > 0);
        assert_eq!(p.vm_config["machine-config"]["smt"], json!(false));
    }

    #[test]
    fn tap_and_mac_are_stable_valid_and_distinct() {
        let t = tap_name("4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1");
        assert!(t.len() <= 15 && t.starts_with("k2v"));
        assert_eq!(t, tap_name("4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1"));
        assert_ne!(t, tap_name("4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g2"));
        let m = guest_mac("4f2a9c1d0e7b4a55c3d8e9f0a1b2c3d4-g1");
        assert_eq!(m.len(), 17);
        // Locally administered (bit 1) and unicast (bit 0 clear).
        let first = u8::from_str_radix(&m[..2], 16).unwrap();
        assert_eq!(first & 0b11, 0b10);
    }

    #[test]
    fn the_unit_ends_after_the_guests_own_limit() {
        let p = plan(&granted(start()), &cfg(), &image(), uids()).unwrap();
        assert!(p.argv.contains(&format!("RuntimeMaxSec={}", 7200 + RUNTIME_SLACK_SECS)));
        assert!(p.argv.contains(&"StandardOutput=null".to_string()));
        assert!(p.unit.starts_with(VM_UNIT_PREFIX) && !p.unit.starts_with(super::super::jobs::UNIT_PREFIX));
    }
}
