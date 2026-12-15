//! The Linux job wall, root side (0.46.3, N3; `eval-compute-shape-A` S1).
//!
//! k2-node runs under `NoNewPrivileges` and must never own the jobs' user,
//! so the root executor starts each job for it: one fixed-template verb
//! family on the local socket, asked by the node user only (the peer
//! check), never by the controller. The node chooses the job's command,
//! env and limits (it can run any job anyway); root chooses everything
//! that makes the wall: the user (`job_user` in root-owned
//! `/etc/k2-node/jobs.toml`), the unit's sandbox properties, which paths
//! are writable (only under the node home's `jobs/` and `cache/`, checked
//! after resolving symlinks) and which are gone (the node's `state/` and
//! `run/`, `/etc/k2-node`, the executor's state).
//!
//! A job is `systemd-run --pipe --wait` of `k2-node job-exec <root>/exec.json`
//! as `k2job:<node group>` with the node's stdout/stderr pipes (passed
//! here over the socket with `SCM_RIGHTS`). `RemainAfterExit=yes` keeps
//! the unit loaded after the command ends, so the node reads its result
//! (`status`: exit code, signal, `oom-kill`) and then `release`s it.
//!
//! `jobs.toml` is a separate file (not `admin.toml`, which is strict and
//! read by older executors after a rollback): an older k2-node simply
//! never reads it, and without it there is no wall (jobs run as the node
//! user, as before).
//!
//! **Tenants** (prd-compute-shared-queue-v1 §8.2, S3a): a non-owner
//! server's job (`JobStart.tenant` = its slot 1–7) runs as that slot's own
//! user `k2job-<slot>` with group `k2t-<slot>` (`[tenants]` in `jobs.toml`,
//! written by `tenant.prepare`, see `admin::tenants`), in its own slice,
//! with its own dirs under `<home>-t/<slot>/`, and with every other
//! tenant's root and the owner's job-facing dirs gone. Root decides all of
//! it from root-owned files (`jobs.toml`, `servers.toml`); the node only
//! names the slot. The slot is also in the unit name (`k2job-t<slot>-<16
//! hex>`, V48), so one slot's ops can never address another slot's unit,
//! and a start never stops a running unit.

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use k2_node_proto::admin::{code, AdminRefusal};
use k2_node_proto::share::{self, Network, Slot, OWNER_SLOT};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::exec::Executor;
use k2_brand::PRODUCT_NAME;
use k2_brand::product_name;

/// Root-owned, 0644, in the config dir. Written by `k2-node setup`.
pub const JOBS_FILE: &str = "jobs.toml";

/// The refusal for a unit name that isn't one of this node's job units.
const NOT_A_JOB_UNIT: &str = concat!("not a ", product_name!(), " job unit");

/// The default job user (Linux).
pub const DEFAULT_JOB_USER: &str = "k2job";
/// Every job unit's name starts with this.
pub const UNIT_PREFIX: &str = "k2job-";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobsFile {
    /// The user jobs run as. Never root, never the node user. The owner
    /// server's jobs (slot 0) always run as this user.
    pub job_user: String,
    /// Non-owner servers' job users, by slot (`[tenants] 1 = { user =
    /// "k2job-1", uid = 61001, gid = 61001 }`), written by the executor's
    /// `tenant.prepare` (prd-compute-shared-queue-v1 §8.2, §11.1). A reused
    /// slot always gets a new uid (V64). Absent = no tenant users.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tenants: std::collections::BTreeMap<String, TenantUser>,
    /// Pool hosts: the `microvm` wall's settings ([`super::vm`]). Absent:
    /// no VMs here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microvm: Option<super::vm::MicroVmConfig>,
}

/// One tenant's job user and group (Linux).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TenantUser {
    pub user: String,
    pub uid: u32,
    pub gid: u32,
}

impl JobsFile {
    /// Slot `slot`'s job user; `None` for the owner (it's [`Self::job_user`])
    /// and for a slot with no user yet (its jobs wait, `tenant_wall_missing`).
    pub fn tenant(&self, slot: u8) -> Option<&TenantUser> {
        if slot == k2_node_proto::share::OWNER_SLOT {
            return None;
        }
        self.tenants.get(&slot.to_string())
    }
}

/// `Ok(None)` when missing (no wall set up).
pub fn read_jobs_file(config_dir: &Path) -> Result<Option<JobsFile>, String> {
    let p = config_dir.join(JOBS_FILE);
    let s = match read_root_trusted(&p) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {e}", p.display())),
    };
    toml::from_str(&s).map(Some).map_err(|e| format!("{}: {e}", p.display()))
}

/// Read a file root trusts (who jobs run as): never through a link, and,
/// read as root, only when root owns it and nobody else may write it. The
/// config dir is the machine owner's group's to write (review A M5): a
/// member could swap the file, never make root trust their copy.
pub fn read_root_trusted(p: &Path) -> std::io::Result<String> {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    // O_NONBLOCK: a FIFO planted in the group-writable config dir must
    // never wedge a reader (security review A-N1); a regular file ignores it.
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK).open(p)?;
    let m = f.metadata()?;
    if !m.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{} is not a regular file", p.display())));
    }
    // SAFETY: plain getter.
    if unsafe { libc::geteuid() } == 0 && (m.uid() != 0 || m.mode() & 0o022 != 0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("{} must be root's and writable by root only (uid {}, mode {:o})", p.display(), m.uid(), m.mode() & 0o7777),
        ));
    }
    let mut s = String::new();
    f.read_to_string(&mut s)?;
    Ok(s)
}

/// Check a would-be job user against the node user.
pub fn check_job_user(job_user: &str, node_user: &str) -> Result<(u32, u32), String> {
    if job_user.is_empty() || !job_user.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
        return Err(format!("{job_user:?} is not a plain user name"));
    }
    let (uid, gid) = super::server::user_ids(job_user).ok_or_else(|| format!("{job_user} is not a user on this machine"))?;
    if uid == 0 {
        return Err("jobs never run as root".into());
    }
    if job_user == node_user || super::server::user_ids(node_user).is_some_and(|(n, _)| n == uid) {
        return Err(format!("{job_user} is the node user; jobs need their own user"));
    }
    check_job_account(job_user, gid)?;
    Ok((uid, gid))
}

/// A job user is a bare account (review A L3, M5): no login shell, and no
/// group but its own (systemd gives a unit its user's supplementary
/// groups: group 0 would also lift `ProtectProc`, `adm`/`docker` more).
pub fn check_job_account(user: &str, gid: u32) -> Result<(), String> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let c = std::ffi::CString::new(user).map_err(|_| format!("{user:?} has a NUL"))?;
    // SAFETY: getpwnam with a valid C string; the shell is copied out at once.
    let shell = unsafe {
        let pw = libc::getpwnam(c.as_ptr());
        if pw.is_null() || (*pw).pw_shell.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned()
        }
    };
    if !(shell.ends_with("/nologin") || shell == "/bin/false" || shell == "/usr/bin/false") {
        return Err(format!("{user} has a login shell ({shell}); a job user gets nologin"));
    }
    let groups = supplementary_groups(&c, gid)?;
    if groups.iter().any(|g| *g != gid) {
        return Err(format!("{user} is in other groups ({groups:?}); a job user has only its own"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn supplementary_groups(user: &std::ffi::CStr, gid: u32) -> Result<Vec<u32>, String> {
    let mut n: libc::c_int = 64;
    loop {
        let mut v: Vec<libc::gid_t> = vec![0; n as usize];
        let want = n;
        // SAFETY: a valid C string and a buffer of `n` gids.
        let rc = unsafe { libc::getgrouplist(user.as_ptr(), gid, v.as_mut_ptr(), &mut n) };
        if rc >= 0 {
            v.truncate(n.max(0) as usize);
            return Ok(v);
        }
        if n <= want || n > 65536 {
            return Err("getgrouplist failed".into());
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn supplementary_groups(_user: &std::ffi::CStr, gid: u32) -> Result<Vec<u32>, String> {
    Ok(vec![gid])
}

/// gid of a group name.
pub fn group_id(name: &str) -> Option<u32> {
    let c = std::ffi::CString::new(name).ok()?;
    // SAFETY: getgrnam reads a static buffer; we copy the id out at once.
    unsafe {
        let gr = libc::getgrnam(c.as_ptr());
        if gr.is_null() {
            return None;
        }
        Some((*gr).gr_gid)
    }
}

/// `sudo k2-node admin job-user <name>` (setup): validate and write.
pub fn write_jobs_file(config_dir: &Path, job_user: &str, node_user: &str) -> Result<String, String> {
    check_job_user(job_user, node_user)?;
    // One jobs.toml change at a time with tenant.prepare/wipe (review A M4).
    let _g = crate::util::FileLock::exclusive(&config_dir.join(super::tenants::OPS_LOCK_FILE))?;
    // Keep the tenants `tenant.prepare` wrote, and a pool host's
    // `[microvm]` (the host install's); setup only sets the owner's user.
    let old = read_jobs_file(config_dir).ok().flatten();
    let tenants = old.as_ref().map(|f| f.tenants.clone()).unwrap_or_default();
    let microvm = old.and_then(|f| f.microvm);
    write_jobs(config_dir, &JobsFile { job_user: job_user.to_string(), tenants, microvm })?;
    Ok(format!("jobs run as {job_user}"))
}

/// Write `jobs.toml` (root, 0644: the node reads which slots have users).
pub fn write_jobs(config_dir: &Path, f: &JobsFile) -> Result<(), String> {
    let body = toml::to_string(f).map_err(|e| e.to_string())?;
    let text = format!(
        "# {PRODUCT_NAME} compute node: jobs run as this user in a sandboxed systemd unit (0.46.3).\n\
         # Written by k2-node setup and tenant.prepare; remove the file to go back to jobs as the node user.\n{body}"
    );
    crate::util::atomic_write(&config_dir.join(JOBS_FILE), text.as_bytes(), 0o644)
}

// ── the wire (node ↔ executor) ──────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum JobOp {
    /// Is the wall set up? (job user + systemd).
    Ready,
    /// Start a job. The request is followed by one `SCM_RIGHTS` message
    /// carrying exactly two fds: the job's stdout and stderr; with
    /// `JobStart.stdin` exactly three: stdout, stderr, and the read end of
    /// the pipe the job's secret env arrives on (secret-env SE21).
    Start(JobStart),
    Status { unit: String },
    /// SIGTERM everything in the unit, SIGKILL after its stop timeout
    /// (returns at once).
    Stop { unit: String },
    /// Stop (waits), forget the unit.
    Release { unit: String },
    /// Give a job tree back to the node user (chown, never following a
    /// symlink) so it can delete or reuse it. Only a tree of `slot` (a
    /// 0.46.2 node sends none: the owner's, the only slot it has).
    Reclaim {
        path: PathBuf,
        #[serde(default)]
        slot: Slot,
    },
    /// Can this executor wall tenants from each other, and which slots
    /// have a user? Asked before every tenant start: an older executor
    /// doesn't know this op (it refuses it), so a tenant's job never runs
    /// as the owner's job user there.
    Tenants,
    /// `tenant.prepare` (V54, V64, V75): only for a slot `servers.toml`
    /// approves (pending or active). Idempotent.
    TenantPrepare(share::TenantPrepare),
    /// `tenant.wipe` (V64): only for a slot `servers.toml` no longer
    /// approves (revoked, or no line), with no unit of that slot loaded.
    TenantWipe(share::TenantWipe),
    /// Protocol 9 (C0, vs-live V10): root's copy of the node key's taint
    /// mark, in the executor's state (`key-taint.json`), where a job running
    /// as the node user can't erase it. `mark` set: a job of that key
    /// started under the wall `none` (recorded once, never cleared). The
    /// answer says whether root holds a mark for the key. Needs no wall. An
    /// older executor refuses the op; the node keeps its own mark and asks
    /// again at its next start.
    KeyTaint {
        node_fp: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mark: Option<String>,
    },
    /// GPU jobs S6: the GPU memory a job unit's own processes hold (root
    /// reads the DRM fdinfo of every process in the unit's cgroup:
    /// [`crate::gpu::unit_gpu_mem`]). Read-only. Asked only when `Ready`
    /// said `gpu_usage`: an older executor refuses the op.
    GpuUsage { unit: String },
    /// Pool hosts (pool PRD S2, step 8e1): start a VM from a pool-home
    /// grant ([`super::vmops`]). Asked only when `Ready.microvm.ready`: an
    /// older executor refuses the op. Followed by one `SCM_RIGHTS` message
    /// with the node's channel to the VM's frame worker (step 8e2).
    VmStart(super::vmops::VmStartOp),
    /// The VM's unit state. Key only: the answer carries no account data.
    VmStatus {
        key: String,
    },
    /// Stop the VM's units (returns at once). `account` and `ws_key` must
    /// be the VM's grant's (step 8e2), or it is refused.
    VmStop {
        key: String,
        account: String,
        ws_key: String,
    },
    /// Stop, then once it's gone: caches back to root, the jail deleted,
    /// the ids released. Never blocks: ask again while it says `stopping`.
    /// `account` and `ws_key` as for `VmStop`.
    VmRelease {
        key: String,
        account: String,
        ws_key: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobStart {
    /// The owner's `<job_id>-g<generation>`, a tenant's `t<slot>-<16 hex>`
    /// (`node::job_key`); the unit is `k2job-<key>.service`.
    pub key: String,
    /// The job's dir: `<root>/jobs/<key>` (holds `exec.json`), where
    /// `<root>` is the node home (owner) or `<home>-t/<slot>` (tenant).
    pub root: PathBuf,
    /// More writable dirs: under the job root, the tenant's `cache/`, or
    /// the tenant's `tmp/` itself.
    pub rw: Vec<PathBuf>,
    pub network_none: bool,
    pub mem_bytes: Option<u64>,
    pub cpu_millis: Option<u64>,
    pub stop_grace_secs: u64,
    /// The server's slot on this node (0 = the owner; absent = 0).
    #[serde(default)]
    pub tenant: Slot,
    /// `no-lan`: no private, link-local, tailnet/CGNAT or multicast
    /// address (V62). Root also applies the share's own network.
    #[serde(default)]
    pub no_lan: bool,
    /// Secret-env (SE21, SE22): a third fd follows, the read end of a pipe
    /// that becomes the unit's stdin (the `job-exec` shim reads the secret
    /// env from it). Root never reads it and only checks that it is the
    /// read end of a pipe. Such a unit also gets `LimitCORE=0`. An older
    /// executor ignores the field and refuses the third fd; the node never
    /// sends one unless `Ready` said `stdin` (SV18).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stdin: bool,
    /// The job's time limit (C11, update continuity): the unit gets
    /// `RuntimeMaxSec` = this + [`RUNTIME_MAX_SLACK_SECS`], clamped to
    /// [`RUNTIME_MAX_CAP_SECS`], so a job no node watches still ends at its
    /// limit. An older node sends none (no `RuntimeMaxSec`); an older
    /// executor ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_secs: Option<u64>,
    /// Protocol 9 (C2): run the job as a per-job uid from its slot's pool
    /// ([`super::jobpool`]) instead of the slot's job user; every
    /// read-write path must be inside the job root. The answer's
    /// `uid_index` says which uid. Sent only when `Ready` said `job_uid`;
    /// an older executor ignores the field, so the node fails a start
    /// whose answer has no `uid_index` (never a silent shared uid).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub job_uid: bool,
    /// GPU jobs (0.46.11): one GPU of the asked vendor. Root picks and
    /// leases the device from root-owned `gpu.toml` ([`super::gpu`]); the
    /// node never names one. Sent only when `Ready` listed a GPU for this
    /// slot's server; an older executor ignores it, so the node fails a
    /// start whose answer has no `gpu` (never a job without its GPU).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<k2_node_proto::gpu::GpuAsk>,
    /// prd-compute-blacksmith-class-v1 R2 (§4.4.4): the unit's
    /// `CPUWeight` (100 per guaranteed core, [`job_cpu_weight`]), so jobs
    /// that may burst past their `--cpus` still leave every job its own
    /// `--cpus` on a full node. Root clamps it to systemd's 1–10000 inside
    /// the slot's slice (whose own weight keeps servers apart). Sent only when `Ready`
    /// said `cpu_weight`; absent = no weight (today's unit, byte for byte).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_weight: Option<u64>,
    /// 0.46.14 (`--netns-dummy`, [`k2_node_proto::jobnet`]): with
    /// `network_none`, root makes the job a network namespace of its own
    /// ([`super::netns`]) with these dummy interfaces, up, and the unit
    /// joins it. Sent only when `Ready` said `netns`; an older executor
    /// ignores the field, so the node fails a start whose answer names no
    /// namespace (the job never runs without what it asked for). Absent
    /// when empty (today's start, byte for byte).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub netns_dummies: Vec<k2_node_proto::jobnet::Dummy>,
    /// 0.46.18 (`--userns`, [`k2_node_proto::userns`]): the job may make
    /// user namespaces (its unit skips the namespace rules of
    /// [`crate::jobsec`]; mounts in its own namespace too; the always-denied list stays). The owner's slot only: root
    /// refuses it for any other. Sent only when `Ready` said `userns`;
    /// absent when false (today's start, byte for byte).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub userns: bool,
    /// 0.46.18 (`--no-addr-filter`): with `userns` and `network_none`
    /// (the owner's slot only), the unit gets no `IPAddressDeny=`/
    /// `IPAddressAllow=`; its own network namespace (loopback only) stays
    /// and the shim checks it has nothing but `lo`. Root refuses it
    /// anywhere else. Absent when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_addr_filter: bool,
    /// 0.47.6: bind the job's checkout (`<root>/src`, a plain folder of
    /// the node's, [`check_bind_sources`]) at [`crate::runner::UNIT_SRC`]
    /// in the unit, on its own tmpfs at [`crate::runner::UNIT_WORK`], so
    /// every job builds from one path. Sent only when `Ready` said
    /// `fixed_src_mount` and the job has code; an older executor ignores
    /// the field (and the job's cwd, which is under `/work/src`, is then
    /// missing: it fails at the start, never builds elsewhere). Absent
    /// when false (today's start, byte for byte).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_src_mount: bool,
}

/// systemd's `CPUWeight` range.
pub const CPU_WEIGHT_MIN: u64 = 1;
pub const CPU_WEIGHT_MAX: u64 = 10_000;

/// A job's `CPUWeight`: its guaranteed CPUs (thousandths of a core) as 100
/// per core, within systemd's range (4 CPUs = 400). The guarantee alone,
/// never the tier (K2, 11-11): with the sum of guarantees within the
/// node's CPUs, weights in proportion to the guarantees give every busy job
/// at least its own `--cpus` on a full node; spare cores are shared the
/// same way. Tiers decide only queue order.
pub fn job_cpu_weight(guarantee_millis: u64) -> u64 {
    (guarantee_millis / 10).clamp(CPU_WEIGHT_MIN, CPU_WEIGHT_MAX)
}

/// What a full node's kernel gives each busy job by weight (thousandths of
/// a core): `cap × w / Σw` (cgroup v2 `cpu.weight` sharing among siblings
/// that all want more than they get).
pub fn weighted_shares(cap_millis: u64, weights: &[u64]) -> Vec<u64> {
    let total: u64 = weights.iter().sum::<u64>().max(1);
    weights.iter().map(|w| cap_millis.saturating_mul(*w) / total).collect()
}

/// `RuntimeMaxSec` is the job's limit plus this: while a node runs, it
/// always stops the job at its own limit first (a `timeout` with its log).
pub const RUNTIME_MAX_SLACK_SECS: u64 = 60;
/// No unit runs longer than 7 days, whatever a node asks.
pub const RUNTIME_MAX_CAP_SECS: u64 = 7 * 24 * 3600;

/// What `Tenants` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantWall {
    /// Tenant jobs can run here (Linux, systemd ≥ [`MIN_SYSTEMD_TENANT`],
    /// the job wall set up).
    pub ready: bool,
    /// Why not, when not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    pub systemd: u32,
    /// Slots with a user in `jobs.toml` (`"1" = "k2job-1"`).
    #[serde(default)]
    pub users: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
pub enum JobAnswer {
    /// `stdin`: this executor relays a secret-env stdin pipe (0.46.4,
    /// SE21). An older executor omits it (false): the node then never
    /// offers `secret-env`.
    Ready {
        job_user: String,
        #[serde(default)]
        stdin: bool,
        /// Protocol 9 (C2): secret jobs may run as a per-job uid here
        /// ([`super::jobpool`]). An older executor omits it (false).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        job_uid: bool,
        /// GPU jobs (0.46.11): the GPUs the machine's owner turned on
        /// (`gpu.toml`) whose self-test passed, and who may use each. An
        /// older executor omits it (none).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        gpus: Vec<super::gpu::ReadyGpu>,
        /// GPU jobs S6: this executor answers [`JobOp::GpuUsage`] (a job's
        /// own GPU memory). An older one omits it (false): the node then
        /// never offers `gpu-mem` and can't watch a GPU job's budget.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        gpu_usage: bool,
        /// Cache generations (BK-2): every unit this executor starts has
        /// its slot's `gens/` (and the owner's) in `InaccessiblePaths`
        /// ([`Executor::gone_for`]). An older executor omits it (false):
        /// the node then keeps no generations.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        gens_wall: bool,
        /// prd-compute-blacksmith-class-v1 R2: this executor gives a job
        /// unit the `CPUWeight` its start asks ([`JobStart::cpu_weight`]).
        /// An older one omits it (false): the node then holds every job to
        /// its `--cpus` (no burst), since a burst without weights could
        /// take another job's guarantee.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cpu_weight: bool,
        /// 0.46.14: a `network_none` unit here gets loopback that works
        /// (`IPAddressAllow=localhost`), and this executor makes a job's
        /// own namespace with dummy interfaces ([`JobStart::netns_dummies`];
        /// its self-test passed). An older one omits it (false): the node
        /// then offers neither `job-network` nor `netns-dummy`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        netns: bool,
        /// 0.46.18: every unit this executor starts walls user namespaces
        /// and the syscall denylist ([`crate::jobsec`]), and a start that
        /// says `userns` (the owner's slot only) skips the namespace rules.
        /// An older one omits it (false): the node then never offers
        /// `job-userns`.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        userns: bool,
        /// 0.47.6: this executor binds a start's checkout at `/work/src`
        /// when it asks ([`JobStart::fixed_src_mount`]). An older one
        /// omits it (false): the node then runs jobs in their own folder.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        fixed_src_mount: bool,
        /// Pool hosts (pool PRD S2): the `microvm` wall, when root's
        /// `jobs.toml` has `[microvm]`. An older executor omits it, and an
        /// older node ignores it: no VM is asked of either.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        microvm: Option<super::vm::ReadyMicroVm>,
    },
    Started {
        unit: String,
        /// The per-job uid's pool index, for a `job_uid` start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uid_index: Option<u32>,
        /// GPU jobs (0.46.11): the leased GPU's PCI address, for a `gpu`
        /// start.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gpu: Option<String>,
        /// 0.46.14: the job's own network namespace (`k2job-<key>`), for a
        /// start with `netns_dummies`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        netns: Option<String>,
    },
    Status(UnitStatus),
    Done { detail: Value },
    Refused(AdminRefusal),
    Tenants(TenantWall),
    /// [`JobOp::KeyTaint`]: root holds a taint mark for the key.
    KeyTaint { tainted: bool },
    /// [`JobOp::GpuUsage`].
    GpuUsage(k2_node_proto::gpu::GpuMemUsage),
    /// [`JobOp::VmStart`].
    VmStarted(super::vmops::VmStarted),
    /// [`JobOp::VmRelease`].
    VmRelease(super::vmops::VmRelease),
}

/// What `systemctl show` says about a job unit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitStatus {
    pub loaded: bool,
    pub active_state: String,
    pub sub_state: String,
    /// `success` | `exit-code` | `signal` | `oom-kill` | `timeout` | …
    pub result: String,
    /// `ExecMainCode`: 1 exited, 2 killed, 3 dumped (0 = not yet).
    pub main_code: i32,
    /// The exit status or the signal number.
    pub main_status: i32,
    /// `oom_kill` from the unit's `memory.events`.
    pub oom_kills: u64,
    /// The unit's cgroup (`ControlGroup=`, `/system.slice/…`): the node
    /// reads its `cpu.stat` and `memory.peak` (CE-14, the CE-10 stall
    /// rule). Absent from an older executor (then neither is read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_group: Option<String>,
}

impl UnitStatus {
    /// The command is over (the unit may still hold leftovers until
    /// `stop`). Asked only about a unit that started (`start` waits for it
    /// to load), so one systemd no longer knows ended and was collected:
    /// a stopped unit is unloaded at once, `RemainAfterExit` or not.
    pub fn ended(&self) -> bool {
        !self.loaded || self.active_state == "failed" || self.active_state == "inactive" || (self.active_state == "active" && self.sub_state == "exited")
    }

    /// (exit code, signal) of the main process, when it ended.
    pub fn exit(&self) -> Option<(Option<i32>, Option<i32>)> {
        match self.main_code {
            1 => Some((Some(self.main_status), None)),
            2 | 3 => Some((None, Some(self.main_status))),
            _ => None,
        }
    }

    pub fn oom(&self) -> bool {
        self.result == "oom-kill" || self.oom_kills > 0
    }
}

/// `systemctl show` key=value lines → status.
pub fn parse_show(text: &str) -> UnitStatus {
    let mut s = UnitStatus::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        match k {
            "LoadState" => s.loaded = v == "loaded",
            "ActiveState" => s.active_state = v.to_string(),
            "SubState" => s.sub_state = v.to_string(),
            "Result" => s.result = v.to_string(),
            "ExecMainCode" => s.main_code = v.parse().unwrap_or(0),
            "ExecMainStatus" => s.main_status = v.parse().unwrap_or(0),
            // A plain absolute cgroup path only (it's joined under
            // /sys/fs/cgroup by the node).
            "ControlGroup" if v.starts_with('/') && !v.split('/').any(|c| c == "..") && !v.contains('\0') => s.control_group = Some(v.to_string()),
            _ => {}
        }
    }
    s
}

/// cgroup v2 `memory.events` → `oom_kill` count.
pub fn parse_oom_kills(text: &str) -> u64 {
    text.lines().find_map(|l| l.strip_prefix("oom_kill ")).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

/// Oldest systemd whose unit sandbox has every property the template uses
/// (`ProtectClock`, 245: Ubuntu 20.04, Debian 11, current Arch/Fedora).
pub const MIN_SYSTEMD: u32 = 245;
/// Tenant units also need `ProtectProc=invisible` (247; kernel 5.8), so
/// one tenant's jobs can't see another's processes or command lines (V75),
/// and `PrivateIPC=` (248), always on for them (review A L2).
pub const MIN_SYSTEMD_TENANT: u32 = 248;
/// `PrivateIPC=` (248): used when there, on every unit.
pub const MIN_SYSTEMD_PRIVATE_IPC: u32 = 248;
/// `ProtectProc=invisible` (247): used when there, on every unit.
pub const MIN_SYSTEMD_PROTECT_PROC: u32 = 247;

/// `systemctl --version` → `255` from "systemd 255 (255.4-1ubuntu8)".
pub fn systemd_version(text: &str) -> Option<u32> {
    text.lines().next()?.split_whitespace().nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

fn valid_key(k: &str) -> bool {
    (1..=160).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn unit_name(key: &str) -> Option<String> {
    valid_key(key).then(|| format!("{UNIT_PREFIX}{key}.service"))
}

pub fn valid_unit(u: &str) -> bool {
    u.strip_prefix(UNIT_PREFIX).and_then(|r| r.strip_suffix(".service")).is_some_and(valid_key)
}

/// The slot a job key belongs to (V48): exactly `t<1-7>-<16 lowercase
/// hex>` is that tenant's (`node::job_key`); anything else is the
/// owner's. An owner key always ends in `-g<digits>` and `g` isn't hex,
/// so it can never read as a tenant's.
pub fn key_slot(key: &str) -> Slot {
    let b = key.as_bytes();
    if b.len() == 3 + 16 && b[0] == b't' && b[2] == b'-' && b[3..].iter().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')) {
        let s = b[1].wrapping_sub(b'0');
        if s != OWNER_SLOT && share::valid_slot(s) {
            return s;
        }
    }
    OWNER_SLOT
}

/// The slot of a job unit (`k2job-<key>.service`), when it is one.
pub fn unit_slot(unit: &str) -> Option<Slot> {
    unit.strip_prefix(UNIT_PREFIX).and_then(|r| r.strip_suffix(".service")).filter(|k| valid_key(k)).map(key_slot)
}

/// A tenant's job user and group names.
pub fn tenant_user_name(slot: Slot) -> String {
    format!("{}{slot}", share::TENANT_USER_PREFIX)
}
pub fn tenant_group_name(slot: Slot) -> String {
    format!("k2t-{slot}")
}

/// The slice a slot's units run in: today's `k2-jobs.slice` for the
/// owner; a child slice per tenant (`k2-jobs-t1.slice` is under
/// `k2-jobs.slice` by systemd's naming), with its `CPUWeight` and
/// `TasksMax` set by `tenant.prepare` (V75).
pub fn slice_name(slot: Slot) -> String {
    if slot == OWNER_SLOT {
        "k2-jobs.slice".into()
    } else {
        format!("k2-jobs-t{slot}.slice")
    }
}

/// What `tenant.prepare` / `tenant.wipe` run (the wall isn't offered
/// without them).
/// `unshare` is for the wall's self-test (a walled job can't make a user
/// namespace, SB-A1).
pub const TENANT_TOOLS: &[&str] = &["setfacl", "useradd", "groupadd", "userdel", "groupdel", "unshare"];

/// `no-lan` (V62): every non-public range through which a job could reach
/// a machine on the LAN, the tailnet or a multicast group, and the IPv6
/// encodings of private IPv4 (6to4, NAT64; the fetch path's
/// `is_public_ip` treats them the same, review B3). Loopback stays. At
/// start the unit also gets every on-link prefix and address of this
/// machine ([`lan_deny_extra`]: a dual-stack LAN's global IPv6, a LAN on
/// public IPv4; review A M3).
pub const NO_LAN_DENY: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "224.0.0.0/4",
    "240.0.0.0/4",
    "2002::/16",
    "64:ff9b::/96",
    "64:ff9b:1::/48",
    "fc00::/7",
    "fe80::/10",
    "fec0::/10",
    "ff00::/8",
];

/// `addr` with only its first `len` bits, as `addr/len`.
pub fn prefix_of(addr: std::net::IpAddr, len: u32) -> String {
    use std::net::IpAddr;
    match addr {
        IpAddr::V4(a) => {
            let len = len.min(32);
            let mask = if len == 0 { 0 } else { u32::MAX << (32 - len) };
            format!("{}/{len}", std::net::Ipv4Addr::from(u32::from(a) & mask))
        }
        IpAddr::V6(a) => {
            let len = len.min(128);
            let mask = if len == 0 { 0 } else { u128::MAX << (128 - len) };
            format!("{}/{len}", std::net::Ipv6Addr::from(u128::from(a) & mask))
        }
    }
}

/// This machine's own LAN for `no-lan`: every non-loopback interface's
/// on-link prefix and its own address (sorted, no duplicates).
pub fn lan_deny_extra() -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for (addr, len) in interface_addrs() {
        if addr.is_loopback() || addr.is_unspecified() {
            continue;
        }
        out.insert(prefix_of(addr, len));
        out.insert(prefix_of(addr, if addr.is_ipv4() { 32 } else { 128 }));
    }
    out.into_iter().collect()
}

/// (address, prefix length) of every interface address (getifaddrs).
fn interface_addrs() -> Vec<(std::net::IpAddr, u32)> {
    interface_addrs_named().into_iter().map(|(_, a, l)| (a, l)).collect()
}

/// (interface name, address, prefix length) of every interface address in
/// this process's network namespace (getifaddrs; the wall probe's
/// `ifaddrs`).
pub fn interface_addrs_named() -> Vec<(String, std::net::IpAddr, u32)> {
    let mut out = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills a list we free below.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return out;
    }
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: a node of the list getifaddrs returned.
        let ifa = unsafe { &*cur };
        cur = ifa.ifa_next;
        if ifa.ifa_addr.is_null() || ifa.ifa_netmask.is_null() {
            continue;
        }
        // SAFETY: getifaddrs gives every node a NUL-terminated name.
        let name = if ifa.ifa_name.is_null() {
            String::new()
        } else {
            unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }
                .to_string_lossy()
                .into_owned()
        };
        // SAFETY: sockaddr pointers from getifaddrs, read per family.
        unsafe {
            match (*ifa.ifa_addr).sa_family as i32 {
                libc::AF_INET => {
                    let a = &*(ifa.ifa_addr as *const libc::sockaddr_in);
                    let m = &*(ifa.ifa_netmask as *const libc::sockaddr_in);
                    let addr = std::net::Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr));
                    let len = u32::from_be(m.sin_addr.s_addr).count_ones();
                    out.push((name, std::net::IpAddr::V4(addr), len));
                }
                libc::AF_INET6 => {
                    let a = &*(ifa.ifa_addr as *const libc::sockaddr_in6);
                    let m = &*(ifa.ifa_netmask as *const libc::sockaddr_in6);
                    let addr = std::net::Ipv6Addr::from(a.sin6_addr.s6_addr);
                    let len: u32 = m.sin6_addr.s6_addr.iter().map(|b| b.count_ones()).sum();
                    out.push((name, std::net::IpAddr::V6(addr), len));
                }
                _ => {}
            }
        }
    }
    // SAFETY: the list getifaddrs returned.
    unsafe { libc::freeifaddrs(head) };
    out
}

/// Everything root decides about one job unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitPlan {
    pub unit: String,
    pub job_uid: u32,
    pub group_gid: u32,
    pub root: PathBuf,
    pub rw: Vec<PathBuf>,
    /// InaccessiblePaths (missing ones are skipped: `-` prefix).
    pub gone: Vec<PathBuf>,
    /// The job's effective network (the node's ask; for a tenant also its
    /// share's, the narrower wins).
    pub network: Network,
    pub mem_bytes: Option<u64>,
    pub cpu_millis: Option<u64>,
    /// R2: `CPUWeight` (already clamped), or none.
    pub cpu_weight: Option<u64>,
    pub stop_grace_secs: u64,
    /// The installed `k2-node` (its `job-exec` shim).
    pub binary: PathBuf,
    pub slice: String,
    /// `ProtectProc=invisible` (systemd ≥ 247; required for tenants).
    pub protect_proc: bool,
    /// `PrivateIPC=yes` (systemd ≥ 248).
    pub private_ipc: bool,
    /// `no-lan` only: this machine's own on-link prefixes and addresses,
    /// denied beside [`NO_LAN_DENY`].
    pub lan_extra: Vec<String>,
    /// Secret-env (SE22): no core dumps (`LimitCORE=0`).
    pub no_core: bool,
    /// A `team` tenant's unit (SB-A1): no new user or network namespaces
    /// ([`TEAM_RESTRICT_NAMESPACES`]), whatever the host's AppArmor sysctl
    /// says. The owner's and `own` tenants' units keep them (Chromium's
    /// sandbox in Playwright tests needs a user namespace).
    pub restrict_userns: bool,
    /// 0.46.18 (`--userns`, the owner's slot only): the unit skips the
    /// user-namespace and mount rules ([`crate::jobsec`]); the always-denied list stays. Never
    /// with `restrict_userns`.
    pub userns: bool,
    /// 0.46.18, without `userns`: the job runs in a user namespace of its
    /// own (`PrivateUsers=yes`) whose `max_user_namespaces` root sets to 0
    /// as the unit starts ([`set_job_userns_limit`]): that namespace only,
    /// never the node's sysctl. Off where systemd can't make one
    /// ([`Executor::own_userns_ready`]); the filter still refuses.
    pub own_userns: bool,
    /// 0.46.18 `--no-addr-filter` (with `userns` at `network` none): no
    /// `IPAddressDeny=`/`IPAddressAllow=`; the namespace stays, and the
    /// shim checks it holds loopback alone ([`crate::jobsec::ENV_NET`]).
    pub no_addr_filter: bool,
    /// systemd ≥ 247: the denylist's entries say `:EPERM` (refused); an
    /// older systemd kills the process instead (still a refusal).
    pub syscall_errno: bool,
    /// 0.46.18, a `--userns` unit on a kernel that restricts user
    /// namespaces for unconfined processes (Ubuntu 23.10+): the AppArmor
    /// profile that lets it make one ([`super::apparmor`]), loaded by root
    /// before the start. None anywhere else.
    pub apparmor_profile: Option<String>,
    /// `RuntimeMaxSec` (already clamped), or none.
    pub runtime_max_secs: Option<u64>,
    /// GPU jobs (0.46.11): the leased device, or none (then the argv is
    /// byte-identical to a unit without GPU jobs).
    pub gpu: Option<super::gpu::GpuUnit>,
    /// 0.46.14, `network` none only: the job's own namespace root made
    /// ([`super::netns`]), joined with `NetworkNamespacePath=` instead of
    /// `PrivateNetwork=yes`.
    pub netns: Option<PathBuf>,
    /// 0.46.14, `network` none only: the dummy interfaces' prefixes the
    /// unit's address filter lets through beside loopback (they exist only
    /// in the job's own namespace, which has no route out).
    pub allow_ips: Vec<String>,
    /// 0.47.6: `<root>/src` bound at `/work/src` on a tmpfs at `/work`
    /// ([`JobStart::fixed_src_mount`]).
    pub fixed_src_mount: bool,
}

/// The unit's `RuntimeMaxSec` for a node's `max_secs` (C11): an integer,
/// the limit plus the slack, never over the cap; 0 or none = none.
pub fn runtime_max(max_secs: Option<u64>) -> Option<u64> {
    max_secs.filter(|m| *m > 0).map(|m| m.saturating_add(RUNTIME_MAX_SLACK_SECS).min(RUNTIME_MAX_CAP_SECS))
}

/// What a `team` tenant's unit may never create (SB-A1): the kernel's
/// user-namespace and network-namespace code is reachable from inside
/// them, so another server's jobs keep away from it on every node.
pub const TEAM_RESTRICT_NAMESPACES: &str = "RestrictNamespaces=~user net";

/// Every other unit without `--userns` (0.46.18): no user namespaces.
pub const RESTRICT_USER_NAMESPACES: &str = "RestrictNamespaces=~user";

/// The `IPAddressAllow=` every job unit with an address filter gets
/// (`none` and `no-lan`): systemd's `localhost` is 127.0.0.0/8 and ::1,
/// and an allow wins over any deny. A k2-node 0.46.14 `none` unit had
/// `IPAddressDeny=any` without it, so its loopback packets were dropped
/// and a connect to 127.0.0.1 hung (the job-exec shim's loopback check,
/// [`crate::wall::loopback_check`], now fails such a job at once).
pub const LOOPBACK_ALLOW: &str = "localhost";

/// The keywords systemd takes in `IPAddressAllow=`/`IPAddressDeny=`.
pub const IP_ACCESS_KEYWORDS: &[&str] = &["any", "localhost", "link-local", "multicast"];

/// Whether systemd-run can parse an `IPAddressAllow=`/`IPAddressDeny=`
/// value (systemd 255 `bus_append_cgroup_property`, client side): one of
/// [`IP_ACCESS_KEYWORDS`] alone, or space-separated addresses/prefixes and
/// no keyword. A keyword beside a prefix is "Failed to parse IP address
/// prefix: localhost" and systemd-run exits 1 before any unit exists (the
/// 0.46.15 `--netns-dummy` start failure on a compute node).
pub fn ip_access_value_ok(v: &str) -> bool {
    if IP_ACCESS_KEYWORDS.contains(&v) {
        return true;
    }
    let mut words = v.split_ascii_whitespace().peekable();
    words.peek().is_some()
        && words.all(|w| {
            let (addr, len) = match w.split_once('/') {
                Some((a, l)) => (a, Some(l)),
                None => (w, None),
            };
            match addr.parse::<std::net::IpAddr>() {
                Ok(ip) => {
                    let max = if ip.is_ipv4() { 32 } else { 128 };
                    len.is_none_or(|l| l.parse::<u8>().is_ok_and(|l| l <= max))
                }
                Err(_) => false,
            }
        })
}

/// The fixed template (argv[0] is `systemd-run`).
pub fn systemd_run_argv(p: &UnitPlan) -> Vec<String> {
    let mut a: Vec<String> = vec![
        "systemd-run".into(),
        format!("--unit={}", p.unit),
        format!("--description=K2 compute job {}", p.unit.trim_end_matches(".service")),
        "--quiet".into(),
        "--pipe".into(),
        "--wait".into(),
        format!("--slice={}", p.slice),
        format!("--uid={}", p.job_uid),
        format!("--gid={}", p.group_gid),
        format!("--working-directory={}", p.root.display()),
    ];
    // GPU jobs: which device, from root's lease (the `job-exec` shim keeps
    // exactly these from its own env).
    if let Some(g) = &p.gpu {
        for (k, v) in super::gpu::gpu_env(g) {
            a.push(format!("--setenv={k}={v}"));
        }
        // GPU jobs S3: the job's own runtime dir (the shim makes it 0700),
        // so a headless compositor can make its socket. It goes with the
        // job root.
        a.push(format!("--setenv={}={}", k2_node_proto::gpu::ENV_RUNTIME_DIR, p.root.join(k2_node_proto::gpu::RUNTIME_DIR).display()));
    }
    // 0.46.18: which syscall rules the `job-exec` shim installs (root's
    // word, in the unit's own env).
    let shim_mode = if p.userns {
        crate::jobsec::USERNS_ALLOW
    } else if p.own_userns {
        crate::jobsec::USERNS_DENY_LIMIT
    } else {
        crate::jobsec::USERNS_DENY
    };
    a.push(format!("--setenv={}={shim_mode}", crate::jobsec::ENV_USERNS));
    if p.no_addr_filter && p.network == Network::None {
        // The shim checks the namespace holds loopback alone.
        a.push(format!("--setenv={}={}", crate::jobsec::ENV_NET, crate::jobsec::NET_LO_ONLY));
    }
    let mut prop = |s: String| {
        a.push("-p".into());
        a.push(s);
    };
    for s in [
        "RemainAfterExit=yes",
        "KillMode=control-group",
        "OOMPolicy=stop",
        "UMask=0002",
        "NoNewPrivileges=yes",
        "ProtectSystem=strict",
        "ProtectHome=yes",
        super::gpu::private_devices(p.gpu.as_ref().map(|g| g.mode)),
        "ProtectKernelTunables=yes",
        "ProtectKernelModules=yes",
        "ProtectKernelLogs=yes",
        "ProtectControlGroups=yes",
        "ProtectClock=yes",
        "RestrictSUIDSGID=yes",
        "RestrictRealtime=yes",
        "LockPersonality=yes",
        "TasksMax=8192",
        "LimitNOFILE=65536",
        // The job's own `/dev/shm` (PrivateDevices keeps the host's): no
        // shared-memory name squatting between jobs or tenants.
        "TemporaryFileSystem=/dev/shm:mode=1777",
        // SysV/POSIX IPC objects of the job's user go when its last unit
        // ends (a reused slot never inherits them, V64).
        "RemoveIPC=yes",
    ] {
        prop(s.to_string());
    }
    if p.protect_proc {
        // Other users' processes and command lines are invisible (T4).
        // Not `ProcSubset=pid`: build tools read /proc/meminfo (V75).
        prop("ProtectProc=invisible".into());
    }
    if p.private_ipc {
        prop("PrivateIPC=yes".into());
    }
    if p.no_core {
        // A secret job's memory never lands in a core file (SE22).
        prop("LimitCORE=0".into());
    }
    // 0.46.18: no user namespaces unless the job has `--userns` (a team
    // tenant's unit never makes network namespaces either). One
    // `RestrictNamespaces=` line: clone3 → ENOSYS, clone/unshare with
    // CLONE_NEWUSER → EPERM.
    if p.restrict_userns {
        prop(TEAM_RESTRICT_NAMESPACES.into());
    } else if !p.userns {
        prop(RESTRICT_USER_NAMESPACES.into());
    }
    if let Some(a) = p.apparmor_profile.as_ref().filter(|_| p.userns) {
        // Ubuntu 23.10+: the one profile that lets this unit make user
        // namespaces (no `-`: a profile that isn't loaded fails the start).
        prop(format!("AppArmorProfile={a}"));
    }
    if !p.userns && p.own_userns {
        // The job's own user namespace, whose limit root sets to 0.
        prop("PrivateUsers=yes".into());
    }
    for s in crate::jobsec::unit_props(p.userns, p.syscall_errno) {
        prop(s);
    }
    prop(format!("TimeoutStopSec={}", p.stop_grace_secs.clamp(1, 600)));
    if let Some(m) = p.runtime_max_secs {
        prop(format!("RuntimeMaxSec={m}"));
    }
    // The job's /tmp and /var/tmp are its own folders in its job root (not
    // PrivateTmp, whose /var/tmp/systemd-private-* sits outside the slot):
    // what a job writes there is counted in its server's disk use and
    // goes with the job (security review B, F1). Still the job's alone:
    // no other job's unit binds them. No `-`: a missing folder fails the
    // start instead of leaving the host's /tmp in place.
    let mut binds = format!("{}:/tmp {}:/var/tmp", p.root.join(crate::runner::JOB_TMP).display(), p.root.join(crate::runner::JOB_VAR_TMP).display());
    if p.fixed_src_mount {
        // 0.47.6: the checkout at one path for every job ([`UnitPlan::fixed_src_mount`]).
        // `/work` doesn't exist under `ProtectSystem=strict`'s read-only
        // `/`: the unit gets its own tmpfs there (like `/dev/shm`), and the
        // bind goes on it, in the unit's mount namespace alone.
        prop(format!("TemporaryFileSystem={}:mode=0755", crate::runner::UNIT_WORK));
        binds.push_str(&format!(" {}:{}", p.root.join("src").display(), crate::runner::UNIT_SRC));
    }
    prop(format!("BindPaths={binds}"));
    let mut rw = vec![p.root.display().to_string()];
    rw.extend(p.rw.iter().map(|x| x.display().to_string()));
    prop(format!("ReadWritePaths={}", rw.join(" ")));
    let gone: Vec<String> = p.gone.iter().map(|x| format!("-{}", x.display())).collect();
    if !gone.is_empty() {
        prop(format!("InaccessiblePaths={}", gone.join(" ")));
    }
    if let Some(m) = p.mem_bytes.filter(|m| *m > 0) {
        // 0.47.6: reclaim (the page cache first) from 90% of the limit,
        // before the limit's OOM kill. In bytes: systemd reads a `%`
        // against the host's RAM, not MemoryMax.
        let high = crate::memwatch::memory_high(m);
        if high > 0 {
            prop(format!("MemoryHigh={high}"));
        }
        prop(format!("MemoryMax={m}"));
        prop("MemorySwapMax=0".into());
    }
    if let Some(c) = p.cpu_millis.filter(|c| *c > 0) {
        // thousandths of a core → percent of one core (≥ 1%).
        prop(format!("CPUQuota={}%", (c / 10).max(1)));
    }
    if let Some(w) = p.cpu_weight {
        prop(format!("CPUWeight={}", w.clamp(CPU_WEIGHT_MIN, CPU_WEIGHT_MAX)));
    }
    match p.network {
        Network::None => {
            // The job's own namespace: root's, with its dummy interfaces
            // (0.46.14), or a fresh one with loopback only.
            match &p.netns {
                Some(path) => prop(format!("NetworkNamespacePath={}", path.display())),
                None => prop("PrivateNetwork=yes".into()),
            }
            // 0.46.18 `--no-addr-filter` (the owner's `--userns` job): no
            // address filter, so packets between the job's own namespaces
            // reach their interfaces; the namespace itself is the wall.
            if !p.no_addr_filter {
                prop("IPAddressDeny=any".into());
                // Its own loopback works (the namespace's; nothing outside it),
                // and its dummy interfaces' addresses (0.46.14), each in its own
                // assignment (systemd merges them): systemd-run takes a keyword
                // (`localhost`, `any`, …) only as a whole value, so
                // `localhost 10.254.254.1/32` fails to parse in systemd-run
                // itself, before any unit exists ([`ip_access_value_ok`]).
                prop(format!("IPAddressAllow={LOOPBACK_ALLOW}"));
                if !p.allow_ips.is_empty() {
                    prop(format!("IPAddressAllow={}", p.allow_ips.join(" ")));
                }
            }
            // The resolver's local sockets would still answer from outside
            // the namespace (DNS as a side channel).
            prop("InaccessiblePaths=-/run/systemd/resolve -/run/nscd -/var/run/nscd".into());
        }
        Network::NoLan => {
            let mut deny: Vec<String> = NO_LAN_DENY.iter().map(|s| s.to_string()).collect();
            deny.extend(p.lan_extra.iter().cloned());
            prop(format!("IPAddressDeny={}", deny.join(" ")));
            // 0.46.17: loopback is allowed outright, as under `none`. systemd
            // lets through what `IPAddressAllow=` matches whatever the deny
            // list says, so an on-link prefix of this machine wide enough to
            // cover 127.0.0.0/8 or ::1 ([`lan_deny_extra`]: an interface
            // with a /0 or a very short mask) can never drop the job's own
            // loopback. A dropped loopback packet doesn't fail: a connect
            // to a server the job started just hangs.
            prop(format!("IPAddressAllow={LOOPBACK_ALLOW}"));
        }
        Network::On => {}
    }
    // GPU jobs (0.46.11): the leased render node only ([`super::gpu`]).
    if let Some(g) = &p.gpu {
        for s in super::gpu::gpu_props(g) {
            prop(s);
        }
    }
    a.push("--".into());
    a.push(p.binary.display().to_string());
    a.push("job-exec".into());
    a.push(p.root.join(crate::wall::EXEC_SPEC).display().to_string());
    a
}

/// The wall's self-test, run inside a throwaway unit: root's processes are
/// hidden, `/dev/shm` is the unit's own, and no user namespace can be made
/// (a team tenant's limit, SB-A1). `unshare` must be there to prove the
/// last one, so its absence fails the test rather than passing it.
pub const WALL_SELFTEST_SCRIPT: &str =
    "test ! -e /proc/1/cmdline && test -z \"$(ls -A /dev/shm)\" && command -v unshare >/dev/null && ! unshare -U true 2>/dev/null && echo k2-wall-ok";

/// 0.46.18: a unit that ran (or would have run) under K2's AppArmor
/// profile is gone: the last one unloads it and deletes its file.
fn userns_unit_ended(unit: &str) {
    let mut live = super::apparmor::live().lock().unwrap_or_else(|e| e.into_inner());
    if live.end(unit) {
        if let Err(e) = super::apparmor::unload_and_remove() {
            crate::nlog!("job user namespaces: couldn't remove the AppArmor profile after {unit}: {e}");
        }
    }
}

/// 0.46.18: the job units running under K2's AppArmor profile (their
/// `AppArmorProfile=`), for [`super::apparmor::sweep`].
fn units_with_userns_profile() -> Vec<String> {
    let list = systemctl(&["list-units", "--all", "--plain", "--no-legend", "k2job-*.service"]).unwrap_or_default();
    list.lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|u| valid_unit(u))
        .filter(|u| systemctl(&["show", "--property=AppArmorProfile", "--value", u]).is_ok_and(|v| v.contains(super::apparmor::PROFILE)))
        .map(str::to_string)
        .collect()
}

/// 0.46.18: `--userns` is the node owner's own server's (slot 0) alone,
/// never a tenant's, whatever its trust.
pub fn userns_slot_check(userns: bool, tenant: Slot) -> Result<(), AdminRefusal> {
    if userns && tenant != OWNER_SLOT {
        return Err(refuse(
            k2_node_proto::userns::codes::USERNS_OWNER_ONLY,
            format!("--userns is only for the node owner's own server's jobs; slot {tenant} is a tenant of this node"),
        ));
    }
    Ok(())
}

/// 0.46.18: `--no-addr-filter` goes only with `--userns` (the owner's
/// slot, [`userns_slot_check`]) on a job at `network` none in a namespace
/// with loopback alone (no `--netns-dummy`); else refused.
pub fn no_addr_filter_check(no_addr_filter: bool, userns: bool, network: Network, dummies: usize) -> Result<(), AdminRefusal> {
    use k2_node_proto::userns::codes;
    if no_addr_filter && (!userns || network != Network::None || dummies > 0) {
        return Err(refuse(
            codes::NO_ADDR_FILTER_INVALID,
            "--no-addr-filter goes only with --userns and --network none (the job's own namespace, loopback only, no --netns-dummy)",
        ));
    }
    Ok(())
}

/// Whether a `/proc/<pid>/uid_map` is a namespace of its own: anything
/// but the initial namespace's one line `0 0 4294967295`.
pub fn own_uid_map(map: &str) -> bool {
    let lines: Vec<Vec<&str>> = map.lines().map(|l| l.split_whitespace().collect::<Vec<&str>>()).filter(|w| !w.is_empty()).collect();
    !lines.is_empty() && lines != [vec!["0", "0", "4294967295"]]
}

/// One look at a job unit's main process, for [`wait_own_userns`].
#[derive(Debug)]
pub enum MainNs<T> {
    /// The unit has ended: its shim needs no limit.
    Ended,
    /// No main process yet (`MainPID=0`), or one whose namespace couldn't
    /// be opened (it went): why. MainPID is read again.
    NotYet(String),
    /// The main process (this pid) is still in the machine's own user
    /// namespace. systemd publishes MainPID at the fork (`Type=simple`),
    /// and the child sets up `PrivateUsers=yes` only after the unit's
    /// cgroup and mount namespace (systemd 255: `exec_invoke`, after
    /// `apply_mount_namespace`), so for a moment it is root's. Nothing of
    /// the job runs then: the shim isn't exec'd yet, and it waits for the
    /// limit itself ([`crate::jobsec::wait_for_limit`]).
    Host(u32),
    /// The main process is in a user namespace other than the machine's
    /// (what the look holds: the open namespace).
    Own(T),
}

/// What [`wait_own_userns`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum OwnNs<T> {
    Ready(T),
    Ended,
}

/// 0.46.19: wait until `look` sees the unit's main process in a user
/// namespace of its own, or the unit end, looking every `poll` (each look
/// reads MainPID again). Past `timeout` it fails, and the caller stops the
/// unit: never a job without its limit. 0.46.18 refused at the first
/// MainPID, which systemd publishes before the namespace exists.
pub fn wait_own_userns<T>(unit: &str, timeout: Duration, poll: Duration, mut look: impl FnMut() -> Result<MainNs<T>, String>) -> Result<OwnNs<T>, String> {
    let t0 = Instant::now();
    loop {
        let why = match look()? {
            MainNs::Own(t) => return Ok(OwnNs::Ready(t)),
            MainNs::Ended => return Ok(OwnNs::Ended),
            MainNs::NotYet(why) => why,
            MainNs::Host(pid) => format!("{unit}'s process {pid} is still in the machine's own user namespace; its limit is never set there"),
        };
        if t0.elapsed() > timeout {
            return Err(format!("{why} (after {timeout:?})"));
        }
        std::thread::sleep(poll);
    }
}

/// 0.46.19: whether a unit ended after it started, for
/// [`set_job_userns_limit`]: a loaded unit whose start job hasn't run yet
/// is `inactive` too (systemd answers D-Bus before it runs its job queue),
/// and it hasn't ended. `inactive_exit` is its
/// `InactiveExitTimestampMonotonic` (0, or unreadable: it never started).
pub fn ended_after_start(s: &UnitStatus, inactive_exit: &str) -> bool {
    if !s.loaded || s.active_state == "failed" {
        return true;
    }
    s.ended() && inactive_exit.trim().parse::<u64>().is_ok_and(|t| t > 0)
}

/// 0.46.18: set `max_user_namespaces` to 0 in a job unit's own user
/// namespace (`PrivateUsers=yes`), as root, right after the unit starts;
/// the shim waits for it before it runs anything. Only that namespace:
/// the unit's main process must be in the unit's cgroup and in a user
/// namespace other than root's own, or nothing is written (the machine's
/// sysctl is never touched: rootless Podman for Apps and the sandbox need
/// it). A unit whose shim already ended needs nothing. 0.46.19: it waits
/// for that namespace ([`wait_own_userns`]).
#[cfg(not(target_os = "linux"))]
pub fn set_job_userns_limit(_unit: &str, _timeout: Duration) -> Result<(), String> {
    Err("user namespaces are Linux's".into())
}

/// The Linux half of [`set_job_userns_limit`] (see there).
#[cfg(target_os = "linux")]
pub fn set_job_userns_limit(unit: &str, timeout: Duration) -> Result<(), String> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::CommandExt;
    let own_ino = std::fs::metadata("/proc/self/ns/user").map_err(|e| format!("stat /proc/self/ns/user: {e}"))?.ino();
    let init_ino = std::fs::metadata("/proc/1/ns/user").map_err(|e| format!("stat /proc/1/ns/user: {e}"))?.ino();
    let ended = || unit_status(unit).is_ok_and(|s| ended_after_start(&s, &systemctl(&["show", "--property=InactiveExitTimestampMonotonic", "--value", unit]).unwrap_or_default()));
    let look =|| -> Result<MainNs<(u32, std::fs::File)>, String> {
        let text = systemctl(&["show", "--property=MainPID", unit])?;
        let pid = text.lines().find_map(|l| l.strip_prefix("MainPID=")).and_then(|v| v.trim().parse::<u32>().ok()).unwrap_or(0);
        if pid == 0 {
            return Ok(if ended() { MainNs::Ended } else { MainNs::NotYet(format!("{unit} has no main process")) });
        }
        let ns_path = format!("/proc/{pid}/ns/user");
        let c_ns = std::ffi::CString::new(ns_path.clone()).map_err(|e| e.to_string())?;
        // SAFETY: open(2) on a NUL-terminated path; the fd is owned below.
        let raw = unsafe { libc::open(c_ns.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
        if raw < 0 {
            let e = std::io::Error::last_os_error();
            return Ok(if ended() { MainNs::Ended } else { MainNs::NotYet(format!("open {ns_path}: {e}")) });
        }
        // SAFETY: a fresh fd from open(2), owned from here on. Held open, it
        // names that process's namespace even if the pid goes; the checks
        // below prove the process was the unit's and the namespace isn't
        // root's own.
        let ns = std::fs::File::from(unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) });
        let ns_ino = ns.metadata().map_err(|e| format!("stat {ns_path}: {e}"))?.ino();
        Ok(if ns_ino == own_ino || ns_ino == init_ino { MainNs::Host(pid) } else { MainNs::Own((pid, ns)) })
    };
    let (pid, ns) = match wait_own_userns(unit, timeout, Duration::from_millis(10), look)? {
        OwnNs::Ended => return Ok(()),
        OwnNs::Ready(x) => x,
    };
    let cg = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).map_err(|e| format!("read /proc/{pid}/cgroup: {e}"))?;
    if !cg.lines().any(|l| l.ends_with(&format!("/{unit}"))) {
        return Err(format!("process {pid} isn't {unit}'s any more"));
    }
    let c_sysctl = std::ffi::CString::new(crate::jobsec::MAX_USER_NAMESPACES).map_err(|e| e.to_string())?;
    let fd = ns.as_raw_fd();
    let mut cmd = std::process::Command::new(find_program("true").ok_or("true not found")?);
    cmd.env_clear().current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: only async-signal-safe syscalls between fork and exec: the
    // child (one thread) joins the job's user namespace, where root has
    // every capability, and writes the sysctl there (/proc/sys/user/* is
    // the caller's own namespace's).
    unsafe {
        cmd.pre_exec(move || {
            if libc::setns(fd, libc::CLONE_NEWUSER) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            let f = libc::open(c_sysctl.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
            if f < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let n = libc::write(f, b"0\n".as_ptr().cast(), 2);
            let e = std::io::Error::last_os_error();
            libc::close(f);
            if n != 2 {
                return Err(e);
            }
            Ok(())
        });
    }
    let what = format!("set {} in {unit}'s user namespace", crate::jobsec::MAX_USER_NAMESPACES);
    let st = cmd.status().map_err(|e| format!("{what}: {e}"))?;
    if !st.success() {
        return Err(format!("{what}: {st}"));
    }
    drop(ns);
    Ok(())
}

/// Whether a slot's unit gets [`TEAM_RESTRICT_NAMESPACES`]: every tenant
/// unless its `servers.toml` line says `own`. The owner (slot 0) and `own`
/// servers keep today's unit.
pub fn team_unit(slot: Slot, trust: Option<share::Trust>) -> bool {
    slot != OWNER_SLOT && trust != Some(share::Trust::Own)
}

fn refuse(c: &str, m: impl Into<String>) -> AdminRefusal {
    AdminRefusal::new(c, m)
}

/// The secret-env stdin fd (SE21) must be the read end of a pipe: a FIFO
/// opened read-only. Root checks only the fd's type and mode (`fstat`,
/// `F_GETFL`), never reads it and never opens a path for it.
pub fn check_stdin_pipe(fd: &OwnedFd) -> Result<(), AdminRefusal> {
    use std::os::fd::AsRawFd;
    let raw = fd.as_raw_fd();
    // SAFETY: fstat on a valid fd we own, into a zeroed stat.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(raw, &mut st) } != 0 {
        return Err(refuse(code::BAD_ARGS, "the stdin fd can't be inspected"));
    }
    if st.st_mode & libc::S_IFMT != libc::S_IFIFO {
        return Err(refuse(code::BAD_ARGS, "the stdin fd must be a pipe"));
    }
    // SAFETY: F_GETFL on a valid fd.
    let fl = unsafe { libc::fcntl(raw, libc::F_GETFL) };
    if fl < 0 || fl & libc::O_ACCMODE != libc::O_RDONLY {
        return Err(refuse(code::BAD_ARGS, "the stdin fd must be a pipe's read end"));
    }
    Ok(())
}

fn canon(p: &Path) -> Result<PathBuf, AdminRefusal> {
    std::fs::canonicalize(p).map_err(|e| refuse(code::BAD_ARGS, format!("{}: {e}", p.display())))
}

/// `child` strictly inside `parent` (both canonical).
fn inside(child: &Path, parent: &Path) -> bool {
    child != parent && child.starts_with(parent)
}

/// Where one slot's job-facing dirs are, as root sees them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotRoots {
    pub jobs: PathBuf,
    pub cache: PathBuf,
    /// The slot's `tmp/` (its sccache socket, V63); may be missing for the
    /// owner (an older node), then nothing matches it.
    pub tmp: Option<PathBuf>,
}

/// One slot's roots, canonical: the node home's for the owner;
/// `<home>-t/<slot>/` for a tenant, which must be exactly that directory
/// (no link anywhere on the way: the parent is root's, 0711).
pub fn slot_roots(home: &Path, slot: Slot) -> Result<SlotRoots, AdminRefusal> {
    let layout = crate::paths::Layout::new(home, "/nonexistent");
    if slot == OWNER_SLOT {
        let tmp = std::fs::canonicalize(layout.tenant(OWNER_SLOT).tmp()).ok();
        return Ok(SlotRoots { jobs: canon(&home.join("jobs"))?, cache: canon(&home.join("cache"))?, tmp });
    }
    if !share::valid_slot(slot) {
        return Err(refuse(code::BAD_ARGS, format!("slot {slot} is out of range")));
    }
    let parent = canon(&layout.tenants_root())?;
    let base = canon(&layout.tenant(slot).root())?;
    if base != parent.join(slot.to_string()) {
        return Err(refuse(code::BAD_ARGS, "a tenant root is a plain folder under the tenants root"));
    }
    Ok(SlotRoots { jobs: canon(&base.join("jobs"))?, cache: canon(&base.join("cache"))?, tmp: Some(canon(&base.join("tmp"))?) })
}

/// The job root and writable dirs, resolved and confined to the slot's
/// `jobs/<one dir>`, `cache/…` and `tmp/` (the owner's under the node
/// home, a tenant's under `<home>-t/<slot>/`, V54).
pub fn check_paths(home: &Path, slot: Slot, root: &Path, rw: &[PathBuf]) -> Result<(PathBuf, Vec<PathBuf>), AdminRefusal> {
    let s = slot_roots(home, slot)?;
    let r = canon(root)?;
    if r.parent() != Some(s.jobs.as_path()) {
        return Err(refuse(code::BAD_ARGS, "a job root is one folder under its server's jobs/"));
    }
    let mut out = Vec::new();
    for p in rw {
        let c = canon(p)?;
        if !(inside(&c, &r) || c == r || inside(&c, &s.cache) || s.tmp.as_ref() == Some(&c)) {
            return Err(refuse(code::BAD_ARGS, format!("{} is outside the job's own folders", p.display())));
        }
        out.push(c);
    }
    Ok((r, out))
}

/// A path `reclaim` may take back for `slot`: a job root or anything under
/// one, or anything under `cache/` (not `cache/` itself), of that slot
/// only, with no link anywhere below the slot's `jobs/` or `cache/`
/// (security review A-disk 1: a link a job planted made root re-own what
/// it pointed at, another server's live tree). Returns the path, link
/// free (root then opens it one component at a time, never following).
pub fn check_reclaim(home: &Path, path: &Path, slot: Slot) -> Result<PathBuf, AdminRefusal> {
    let s = slot_roots(home, slot)?;
    let t = crate::paths::Layout::new(home, "/nonexistent").tenant(slot);
    let c = canon(path)?;
    let no_link = [(t.jobs(), &s.jobs), (t.cache(), &s.cache)].iter().any(|(given, real)| {
        let rel = path.strip_prefix(given).or_else(|_| path.strip_prefix(real));
        match rel {
            Ok(rel) if !rel.as_os_str().is_empty() && rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) => c == real.join(rel),
            _ => false,
        }
    });
    if no_link && (inside(&c, &s.jobs) || inside(&c, &s.cache)) {
        return Ok(c);
    }
    Err(refuse(code::BAD_ARGS, format!("only job folders and caches of server slot {slot}, with no link on the way")))
}

/// The folders bound over a job's /tmp and /var/tmp (`BindPaths`) must be
/// real directories in the checked job root, not links, made by the node
/// (its uid, or root's): never another path bound read-write over the
/// job's /tmp (security review C, L1). With `src` (the fixed checkout
/// mount, 0.47.6) its `src` too: a link planted there would bind any
/// host path at `/work/src`.
pub fn check_bind_sources(root: &Path, node_uid: u32, src: bool) -> Result<(), AdminRefusal> {
    use std::os::unix::fs::MetadataExt;
    let names: &[&str] = if src { &[crate::runner::JOB_TMP, crate::runner::JOB_VAR_TMP, "src"] } else { &[crate::runner::JOB_TMP, crate::runner::JOB_VAR_TMP] };
    for name in names {
        let p = root.join(name);
        let m = std::fs::symlink_metadata(&p).map_err(|e| refuse(code::BAD_ARGS, format!("{}: {e}", p.display())))?;
        if m.file_type().is_symlink() || !m.is_dir() {
            return Err(refuse(code::BAD_ARGS, format!("{} must be a plain folder (not a link)", p.display())));
        }
        if m.uid() != node_uid && m.uid() != 0 {
            return Err(refuse(code::BAD_ARGS, format!("{} must be the node's (uid {}, not {})", p.display(), node_uid, m.uid())));
        }
    }
    Ok(())
}

/// Root: [`check_reclaim`], then the chown walk (fd based, never
/// following a link, from the very path checked).
pub fn reclaim_checked(home: &Path, path: &Path, slot: Slot, uid: u32, gid: u32) -> Result<crate::wall::WalkStats, AdminRefusal> {
    let p = check_reclaim(home, path, slot)?;
    crate::wall::reclaim(&p, uid, gid).map_err(|e| refuse(code::FAILED, e))
}

fn find_program(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file())
}

/// [`find_program`] for the per-job uid pool ([`super::jobpool`]).
pub(crate) fn find_program_in_sbin(name: &str) -> Option<PathBuf> {
    find_program(name)
}

/// needrestart (Ubuntu's nightly apt runs it) restarts services that use
/// an updated library, and a job unit is a service: `systemctl restart`
/// stopped a running job (signal 15) and started an empty copy. A job
/// unit can't refuse it itself: `RefuseManualStart=` also refuses the
/// transient start that creates it (systemd checks it on that start job
/// too), and `RefuseManualStop=` refuses the executor's own `systemctl
/// stop`. So the executor tells needrestart to leave `k2job-*` alone.
pub const NEEDRESTART_DIR: &str = "/etc/needrestart";
/// Under [`NEEDRESTART_DIR`]; read by needrestart.conf's conf.d include.
pub const NEEDRESTART_DROPIN: &str = "conf.d/k2-node.conf";
pub const NEEDRESTART_CONF: &str = "# Written by k2-node's admin executor, which rewrites it when it starts.\n\
# Compute job units (k2job-*.service) each run one job once: a restart\n\
# kills the job and starts an empty copy. needrestart never restarts them.\n\
push @{$nrconf{blacklist_rc}}, qr(^k2job-);\n";

/// Write [`NEEDRESTART_CONF`] when needrestart is installed (`dir`
/// exists) and the file isn't already exactly that. `Ok(true)` when it
/// wrote. Root (the executor's start).
pub fn keep_needrestart_off_job_units(dir: &Path) -> Result<bool, String> {
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Ok(false);
    }
    let p = dir.join(NEEDRESTART_DROPIN);
    if std::fs::read_to_string(&p).ok().as_deref() == Some(NEEDRESTART_CONF) {
        return Ok(false);
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    crate::util::atomic_write(&p, NEEDRESTART_CONF.as_bytes(), 0o644)?;
    Ok(true)
}

pub(crate) fn systemctl(args: &[&str]) -> Result<String, String> {
    let prog = find_program("systemctl").ok_or("systemctl not found")?;
    let out = std::process::Command::new(&prog)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .current_dir("/")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("systemctl: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("systemctl {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// This machine's systemd version (0 when unknown), asked once.
pub fn systemd() -> u32 {
    static V: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *V.get_or_init(|| systemctl(&["--version"]).ok().and_then(|t| systemd_version(&t)).unwrap_or(0))
}

/// Read one unit's status (root).
pub fn unit_status(unit: &str) -> Result<UnitStatus, String> {
    let text = systemctl(&["show", "--property=LoadState,ActiveState,SubState,Result,ExecMainCode,ExecMainStatus,ControlGroup", unit])?;
    let mut s = parse_show(&text);
    if let Some(cg) = text.lines().find_map(|l| l.strip_prefix("ControlGroup=")).filter(|c| c.starts_with('/')) {
        if let Ok(ev) = std::fs::read_to_string(Path::new("/sys/fs/cgroup").join(cg.trim_start_matches('/')).join("memory.events")) {
            s.oom_kills = parse_oom_kills(&ev);
        }
    }
    Ok(s)
}

/// Units being started right now (two starts of one key never race).
fn starting() -> &'static std::sync::Mutex<std::collections::HashSet<String>> {
    static S: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

/// Who a job of one slot runs as, as root decided it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobIds {
    pub user: String,
    pub uid: u32,
    pub gid: u32,
}

/// `servers.toml` as root reads it (`None` = no file: solo mode).
pub fn read_servers(config_dir: &Path) -> Result<Option<share::ServersFile>, String> {
    let p = config_dir.join(share::SERVERS_FILE);
    match std::fs::read_to_string(&p) {
        Ok(s) => {
            let f: share::ServersFile = toml::from_str(&s).map_err(|e| format!("{}: {e}", p.display()))?;
            f.validate().map_err(|e| format!("{}: {e}", p.display()))?;
            Ok(Some(f))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {e}", p.display())),
    }
}

/// A tenant slot's `servers.toml` line, fail closed: no file, a broken
/// file or no line for the slot all refuse.
pub fn tenant_entry(config_dir: &Path, slot: Slot) -> Result<share::ServerEntry, AdminRefusal> {
    let f = read_servers(config_dir)
        .map_err(|e| refuse(share::codes::TENANT_WALL_MISSING, e))?
        .ok_or_else(|| refuse(share::codes::SERVER_NOT_APPROVED, "no servers.toml: this node serves only its owner"))?;
    f.entry(slot).cloned().ok_or_else(|| refuse(share::codes::SERVER_NOT_APPROVED, format!("no server in slot {slot}")))
}

impl Executor {
    pub(crate) fn node_user(&self) -> String {
        super::config::read(&self.paths.admin())
            .ok()
            .flatten()
            .map(|c| c.node_user)
            .unwrap_or_else(|| super::config::default_node_user().to_string())
    }

    /// The job user (jobs.toml) and its uid, or why there's no wall.
    pub fn job_user(&self) -> Result<(String, u32), AdminRefusal> {
        if !cfg!(target_os = "linux") {
            return Err(refuse(code::NOT_CONFIGURED, "the job user wall is Linux only (macOS uses the Seatbelt profile)"));
        }
        let f = read_jobs_file(&self.paths.config_dir)
            .map_err(|e| refuse(code::NOT_CONFIGURED, e))?
            .ok_or_else(|| refuse(code::NOT_CONFIGURED, "no job user set up (sudo k2-node setup creates k2job)"))?;
        let (uid, _) = check_job_user(&f.job_user, &self.node_user()).map_err(|e| refuse(code::NOT_CONFIGURED, e))?;
        let home = self.paths.home.display().to_string();
        if home.starts_with("/home/") || home.starts_with("/root/") || home.starts_with("/run/user/") {
            return Err(refuse(code::NOT_CONFIGURED, "the node home is under /home or /root, which the job unit hides"));
        }
        if find_program("systemd-run").is_none() {
            return Err(refuse(code::NOT_CONFIGURED, "systemd-run not found"));
        }
        let v = systemd();
        if v < MIN_SYSTEMD {
            return Err(refuse(code::NOT_CONFIGURED, format!("systemd {v} is older than {MIN_SYSTEMD} (the job unit's sandbox needs it)")));
        }
        Ok((f.job_user, uid))
    }

    /// Can this machine run tenant jobs at all? (`team_needs_tenant_wall`
    /// otherwise.) The owner's wall plus systemd ≥ 247.
    pub fn tenant_wall_ready(&self) -> Result<(), AdminRefusal> {
        self.job_user().map_err(|e| refuse(share::codes::TENANT_NEEDS_JOB_WALL, e.message))?;
        let v = systemd();
        if v < MIN_SYSTEMD_TENANT {
            return Err(refuse(
                share::codes::TEAM_NEEDS_TENANT_WALL,
                format!("systemd {v} is older than {MIN_SYSTEMD_TENANT}: tenant jobs need ProtectProc=invisible"),
            ));
        }
        for t in TENANT_TOOLS {
            if find_program(t).is_none() {
                return Err(refuse(share::codes::TEAM_NEEDS_TENANT_WALL, format!("{t} not found (tenant users and ACLs need it)")));
            }
        }
        self.wall_selftest().map_err(|e| refuse(share::codes::TEAM_NEEDS_TENANT_WALL, format!("the tenant wall's self-test failed: {e}")))
    }

    /// 0.46.18: can systemd give a job unit a user namespace of its own
    /// (`PrivateUsers=yes`) here? A throwaway unit as the owner's job user
    /// must see a uid map that isn't the machine's whole range. Asked once
    /// per executor process. Without it job units get no namespace of
    /// their own (and no per-namespace limit); the seccomp rules still
    /// refuse user namespaces, so no job loses that wall, and no job fails
    /// for a namespace systemd can't make.
    pub fn own_userns_ready(&self) -> bool {
        static READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *READY.get_or_init(|| match self.own_userns_selftest() {
            Ok(()) => true,
            Err(e) => {
                crate::nlog!("job user namespaces: no namespace of the job's own here ({e}); the syscall filter alone refuses them");
                false
            }
        })
    }

    fn own_userns_selftest(&self) -> Result<(), String> {
        if !cfg!(target_os = "linux") {
            return Err("not Linux".into());
        }
        let ids = self.job_ids(OWNER_SLOT).map_err(|e| e.message)?;
        let prog = find_program("systemd-run").ok_or("systemd-run not found")?;
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unit = format!("{UNIT_PREFIX}userns-selftest-{}-{}.service", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let mut a: Vec<String> = vec![
            format!("--unit={unit}"),
            "--quiet".into(),
            "--wait".into(),
            "--collect".into(),
            "--pipe".into(),
            format!("--uid={}", ids.uid),
            format!("--gid={}", ids.gid),
        ];
        // The job template's namespace-making properties beside it, so a
        // systemd that can't combine them fails here, never a job.
        for p in [
            "NoNewPrivileges=yes",
            "ProtectSystem=strict",
            "ProtectHome=yes",
            "PrivateDevices=yes",
            "ProtectKernelTunables=yes",
            "ProtectControlGroups=yes",
            "TemporaryFileSystem=/dev/shm:mode=1777",
            "PrivateNetwork=yes",
            RESTRICT_USER_NAMESPACES,
            "PrivateUsers=yes",
            "RuntimeMaxSec=20",
        ] {
            a.push("-p".into());
            a.push(p.into());
        }
        a.extend(["--".into(), "/bin/cat".into(), "/proc/self/uid_map".into()]);
        let out = std::process::Command::new(prog)
            .args(&a)
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .current_dir("/")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("systemd-run: {e}"))?;
        let map = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() {
            return Err(format!("{}: {}", out.status, String::from_utf8_lossy(&out.stderr).trim()));
        }
        own_uid_map(&map).then_some(()).ok_or_else(|| format!("the unit's uid map is the machine's ({})", map.trim()))
    }

    /// The wall's runtime check, as root, once per executor process (only
    /// a pass is remembered): a throwaway unit with the tenant template's
    /// sandbox (`ProtectProc=invisible`, `PrivateIPC`, a private
    /// `/dev/shm`, the `no-lan` address filter, `ProtectSystem=strict`)
    /// starts as the owner's job user, and from inside it PID 1 (root's)
    /// is invisible and `/dev/shm` is its own. A kernel without hidepid
    /// (< 5.8), cgroup BPF or IPC namespaces, or a systemd that drops a
    /// property, fails it, and the node offers no `tenant-wall`. It also
    /// proves a team tenant's namespace limit holds (SB-A1): systemd skips
    /// `RestrictNamespaces=` without seccomp, so `unshare -U` must fail
    /// inside the unit.
    pub fn wall_selftest(&self) -> Result<(), String> {
        static PASSED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        if PASSED.get().is_some() {
            return Ok(());
        }
        let ids = self.job_ids(OWNER_SLOT).map_err(|e| e.message)?;
        let prog = find_program("systemd-run").ok_or("systemd-run not found")?;
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let unit = format!("{UNIT_PREFIX}selftest-{}-{}.service", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let mut a: Vec<String> = vec![
            format!("--unit={unit}"),
            "--quiet".into(),
            "--wait".into(),
            "--collect".into(),
            "--pipe".into(),
            format!("--uid={}", ids.uid),
            format!("--gid={}", ids.gid),
        ];
        for p in [
            "NoNewPrivileges=yes".to_string(),
            "ProtectSystem=strict".into(),
            "PrivateTmp=yes".into(),
            "PrivateDevices=yes".into(),
            "ProtectProc=invisible".into(),
            "PrivateIPC=yes".into(),
            "TemporaryFileSystem=/dev/shm:mode=1777".into(),
            format!("IPAddressDeny={}", NO_LAN_DENY.join(" ")),
            TEAM_RESTRICT_NAMESPACES.into(),
            "RuntimeMaxSec=20".into(),
        ] {
            a.push("-p".into());
            a.push(p);
        }
        a.extend(["--".into(), "/bin/sh".into(), "-c".into(), WALL_SELFTEST_SCRIPT.into()]);
        let mut child = std::process::Command::new(prog)
            .args(&a)
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .current_dir("/")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("systemd-run: {e}"))?;
        let t0 = Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
                break s;
            }
            if t0.elapsed() > Duration::from_secs(30) {
                let _ = child.kill();
                let _ = systemctl(&["stop", &unit]);
                return Err("the self-test unit didn't finish within 30 s".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        if status.success() && stdout.trim() == "k2-wall-ok" {
            let _ = PASSED.set(());
            return Ok(());
        }
        Err(format!("{status}: {} {}", stdout.trim(), String::from_utf8_lossy(&out.stderr).trim()))
    }

    /// Who slot `slot`'s jobs run as. The owner: `jobs.toml`'s job user
    /// with the node's group (today's wall). A tenant: its own user and
    /// group from `jobs.toml [tenants]`, checked against the machine's
    /// user database (name, uid and group all as `tenant.prepare` made
    /// them, never root, the node user or the owner's job user), and only
    /// while `servers.toml` says that server is usable. Anything off →
    /// `tenant_wall_missing`: the job waits, it never runs as another user.
    pub fn job_ids(&self, slot: Slot) -> Result<JobIds, AdminRefusal> {
        let (owner_user, owner_uid) = self.job_user()?;
        let node_user = self.node_user();
        let (node_uid, node_gid) = super::server::user_ids(&node_user).ok_or_else(|| refuse(code::NOT_CONFIGURED, "the node user is missing"))?;
        if node_gid == 0 {
            // Group 0 sees every process through `ProtectProc=invisible`
            // (procfs exempts its `gid=`, 0) and reads root-group files.
            return Err(refuse(code::NOT_CONFIGURED, format!("the node user {node_user}'s group is root's; jobs never run in group 0")));
        }
        if slot == OWNER_SLOT {
            return Ok(JobIds { user: owner_user, uid: owner_uid, gid: node_gid });
        }
        self.tenant_wall_ready()?;
        let missing = |m: String| refuse(share::codes::TENANT_WALL_MISSING, m);
        let entry = tenant_entry(&self.paths.config_dir, slot)?;
        if !entry.usable(self.now()) {
            return Err(refuse(share::codes::SERVER_NOT_APPROVED, format!("the server in slot {slot} is {}", entry.status(self.now()).as_str())));
        }
        let f = read_jobs_file(&self.paths.config_dir).map_err(missing)?.ok_or_else(|| missing("no jobs.toml".into()))?;
        let t = f.tenant(slot).ok_or_else(|| missing(format!("slot {slot} has no job user (tenant.prepare)")))?;
        if t.user != tenant_user_name(slot) {
            return Err(missing(format!("slot {slot}'s job user must be {}", tenant_user_name(slot))));
        }
        let (uid, pgid) = super::server::user_ids(&t.user).ok_or_else(|| missing(format!("{} is not a user on this machine", t.user)))?;
        let gid = group_id(&tenant_group_name(slot)).ok_or_else(|| missing(format!("group {} is missing", tenant_group_name(slot))))?;
        if uid != t.uid || gid != t.gid || pgid != gid {
            return Err(missing(format!("{} isn't the user tenant.prepare made (uid/gid changed)", t.user)));
        }
        if uid == 0 || gid == 0 || uid == node_uid || uid == owner_uid || gid == node_gid {
            return Err(missing(format!("{} shares an id with root, the node or the owner's jobs", t.user)));
        }
        Ok(JobIds { user: t.user.clone(), uid, gid })
    }

    /// What the job ops tell the node about tenants.
    pub fn tenant_wall(&self) -> TenantWall {
        let mut w = TenantWall { systemd: systemd(), ..Default::default() };
        match self.tenant_wall_ready() {
            Ok(()) => w.ready = true,
            Err(e) => w.why = Some(format!("{}: {}", e.code, e.message)),
        }
        if let Ok(Some(f)) = read_jobs_file(&self.paths.config_dir) {
            w.users = f.tenants.iter().map(|(k, v)| (k.clone(), v.user.clone())).collect();
        }
        w
    }

    /// [`JobAnswer::Ready`]'s `microvm`: none without `[microvm]`.
    pub fn microvm_ready(&self) -> Option<super::vm::ReadyMicroVm> {
        let f = read_jobs_file(&self.paths.config_dir).ok().flatten()?;
        let cfg = f.microvm?;
        let kvm = cfg!(target_os = "linux") && Path::new("/dev/kvm").exists();
        Some(super::vm::readiness(
            &cfg,
            kvm,
            super::vm::clock_synced(),
            super::vmops::quota_ready(&cfg),
            super::vmops::launcher_ready(),
            self.vm_net_ready(&cfg),
        ))
    }

    /// The job ops (the server checked the peer: root or the node user).
    pub fn handle_job(&self, op: &JobOp, fds: Vec<OwnedFd>) -> JobAnswer {
        let r = match op {
            JobOp::Ready => {
                // 0.46.18: once per executor process, a profile an earlier
                // executor left goes unless a --userns unit still runs.
                static SWEPT: std::sync::Once = std::sync::Once::new();
                if cfg!(target_os = "linux") && (Path::new(super::apparmor::PROFILE_PATH).exists() || super::apparmor::kernel_restricts()) {
                    SWEPT.call_once(|| super::apparmor::sweep(&units_with_userns_profile()));
                }
                self.job_user().map(|(u, _)| JobAnswer::Ready {
                    job_user: u,
                    stdin: true,
                    job_uid: self.job_uid_ready().is_ok(),
                    gpus: self.gpu_ready(),
                    gpu_usage: cfg!(target_os = "linux"),
                    gens_wall: true,
                    cpu_weight: cfg!(target_os = "linux"),
                    netns: cfg!(target_os = "linux") && super::netns::selftest().map_err(|e| crate::nlog!("job network namespaces: self-test failed: {e}")).is_ok(),
                    userns: cfg!(target_os = "linux"),
                    fixed_src_mount: cfg!(target_os = "linux"),
                    microvm: self.microvm_ready(),
                })
            }
            // No job starts while an owner change is unfinished (its trees
            // and users are moving), whatever the node's control says
            // (verification L3).
            JobOp::Start(_) if super::update::control_held(self) => Err(super::owner::in_progress_refusal("a job start")),
            JobOp::Start(s) => self.start_job(s, fds).map(|(unit, uid_index, gpu, netns)| JobAnswer::Started { unit, uid_index, gpu, netns }),
            JobOp::Status { unit } => self.with_unit(unit, |u| unit_status(u).map(JobAnswer::Status)),
            JobOp::Stop { unit } => self.with_unit(unit, |u| systemctl(&["stop", "--no-block", u]).map(|_| JobAnswer::Done { detail: json!({"stopping": u}) })),
            // Never blocks (V58): a job that ignores SIGTERM holds only its
            // own unit until `TimeoutStopSec`; the node polls `status` and
            // releases again once it ended (`reset-failed` forgets it).
            JobOp::Release { unit } => self.with_unit(unit, |u| {
                let stopped = systemctl(&["stop", "--no-block", u]);
                let _ = systemctl(&["reset-failed", u]);
                // 0.46.18: the last --userns unit takes K2's AppArmor
                // profile with it (unloaded, its file deleted).
                userns_unit_ended(u);
                // 0.46.14: its own network namespace goes with it (the
                // namespace itself lives until its last process ends).
                let netns = super::netns::netns_name(u)
                    .filter(|n| super::netns::netns_path(n).exists())
                    .map(|n| match super::netns::remove(&n) {
                        Ok(()) => format!("{n}: removed"),
                        Err(e) => format!("{n}: {e}"),
                    });
                Ok(JobAnswer::Done {
                    detail: json!({"released": u, "stop": stopped.err(), "netns": netns}),
                })
            }),
            JobOp::Reclaim { path, slot } => self.reclaim_path(path, *slot),
            JobOp::Tenants => Ok(JobAnswer::Tenants(self.tenant_wall())),
            JobOp::TenantPrepare(p) => self.tenant_prepare(p).map(|detail| JobAnswer::Done { detail }),
            JobOp::TenantWipe(w) => self.tenant_wipe(w).map(|detail| JobAnswer::Done { detail }),
            JobOp::KeyTaint { node_fp, mark } => self.key_taint(node_fp, mark.as_deref()),
            JobOp::GpuUsage { unit } => self.with_unit(unit, |u| super::gpu::unit_gpu_usage(u).map(JobAnswer::GpuUsage)),
            JobOp::VmStart(_) if super::update::control_held(self) => Err(super::owner::in_progress_refusal("a VM start")),
            JobOp::VmStart(o) => self.vm_start(o, fds).map(JobAnswer::VmStarted),
            JobOp::VmStatus { key } => self.vm_status(key).map(JobAnswer::Status),
            JobOp::VmStop { key, account, ws_key } => self.vm_stop(key, account, ws_key).map(|detail| JobAnswer::Done { detail }),
            JobOp::VmRelease { key, account, ws_key } => self.vm_release(key, account, ws_key).map(JobAnswer::VmRelease),
        };
        r.unwrap_or_else(JobAnswer::Refused)
    }

    /// [`JobOp::KeyTaint`]: read (and with `mark`, add) root's taint mark
    /// for a node key. Audited when a mark is new.
    fn key_taint(&self, node_fp: &str, mark: Option<&str>) -> Result<JobAnswer, AdminRefusal> {
        if !k2_node_proto::ci::is_fp(node_fp) {
            return Err(refuse(code::BAD_ARGS, "node_fp is 64 lowercase hex"));
        }
        let path = self.paths.state_dir.join(crate::statement::TAINT_FILE);
        if let Some(why) = mark {
            let new = crate::statement::mark_taint(&path, node_fp, why, self.now()).map_err(|e| refuse(code::FAILED, e))?;
            if new {
                let _ = self.audit().append(
                    super::store::AuditEntry { event: "key_taint".into(), detail: json!({"node_fp": node_fp, "why": why}), ..Default::default() },
                    self.now(),
                );
            }
            return Ok(JobAnswer::KeyTaint { tainted: true });
        }
        // An unreadable root file is a mark (fail closed).
        let tainted = crate::statement::read_taint(&path).map(|f| f.keys.contains_key(node_fp)).unwrap_or(true);
        Ok(JobAnswer::KeyTaint { tainted })
    }

    /// A K2 job unit (the slot is in its name, so an op can only ever
    /// reach the slot that unit belongs to).
    fn with_unit(&self, unit: &str, f: impl FnOnce(&str) -> Result<JobAnswer, String>) -> Result<JobAnswer, AdminRefusal> {
        if !valid_unit(unit) {
            return Err(refuse(code::BAD_ARGS, NOT_A_JOB_UNIT));
        }
        self.job_user()?;
        f(unit).map_err(|e| refuse(code::FAILED, e))
    }

    fn reclaim_path(&self, path: &Path, slot: Slot) -> Result<JobAnswer, AdminRefusal> {
        self.job_user()?;
        let (uid, node_gid) = super::server::user_ids(&self.node_user()).ok_or_else(|| refuse(code::NOT_CONFIGURED, "the node user is missing"))?;
        // A tenant's trees keep the tenant's group (its next job uses
        // them); the node gets them back as their owner.
        let gid = if slot == OWNER_SLOT {
            node_gid
        } else {
            group_id(&tenant_group_name(slot)).ok_or_else(|| refuse(share::codes::TENANT_WALL_MISSING, "the tenant's group is missing"))?
        };
        let s = reclaim_checked(&self.paths.home, path, slot, uid, gid)?;
        Ok(JobAnswer::Done { detail: json!({"reclaimed": path, "changed": s.changed, "skipped": s.skipped}) })
    }

    /// What a slot's unit may not see beyond the node's own state: the
    /// owner's never sees any tenant root; a tenant's sees no other
    /// tenant's root and nothing of the node home but `toolchains/`
    /// (read-only; the owner's jobs, mirrors, caches, logs and artifacts
    /// are gone, T1/V61).
    pub fn gone_for(&self, slot: Slot) -> Vec<PathBuf> {
        let home = &self.paths.home;
        let layout = crate::paths::Layout::new(home, &self.paths.config_dir);
        let mut gone = vec![home.join("state"), home.join("run"), self.paths.config_dir.clone(), self.paths.state_dir.clone()];
        let troot = layout.tenants_root();
        // Cache generations (prd-compute-blacksmith-class-v1 §4.1.3, BK-2):
        // no job of any slot reaches a generation; it gets a fork. Always
        // listed (a missing path is skipped), so turning the switch on
        // never depends on a unit restart.
        if slot == OWNER_SLOT {
            gone.push(crate::gens::gens_root(home));
            gone.push(troot);
            return gone;
        }
        gone.push(crate::gens::gens_root(&layout.tenant(slot).root()));
        if let Ok(rd) = std::fs::read_dir(home) {
            let mut names: Vec<_> = rd.flatten().map(|e| e.file_name()).filter(|n| n != "toolchains").collect();
            names.sort();
            for n in names {
                let p = home.join(n);
                if !gone.contains(&p) {
                    gone.push(p);
                }
            }
        }
        for other in 0..share::MAX_SLOTS {
            if other != slot && other != OWNER_SLOT {
                gone.push(troot.join(other.to_string()));
            }
        }
        gone
    }

    fn start_job(&self, s: &JobStart, fds: Vec<OwnedFd>) -> Result<(String, Option<u32>, Option<String>, Option<String>), AdminRefusal> {
        // 0.46.18: `--userns` and `--no-addr-filter` are the node owner's
        // own server's alone; a tenant's ask is refused before anything.
        userns_slot_check(s.userns || s.no_addr_filter, s.tenant)?;
        let ids = self.job_ids(s.tenant)?;
        if key_slot(&s.key) != s.tenant {
            return Err(refuse(code::BAD_ARGS, format!("job key {:?} isn't a slot-{} key", s.key, s.tenant)));
        }
        let unit = unit_name(&s.key).ok_or_else(|| refuse(code::BAD_ARGS, "job key is not a plain name"))?;
        let (root, rw) = check_paths(&self.paths.home, s.tenant, &s.root, &s.rw)?;
        let node_uid = super::server::user_ids(&self.node_user()).map(|(u, _)| u).ok_or_else(|| refuse(code::NOT_CONFIGURED, "the node user is missing"))?;
        check_bind_sources(&root, node_uid, s.fixed_src_mount)?;
        // C2: a per-job uid writes only its own job root (so its files can
        // only be there when the pool proves it empty for reuse).
        if s.job_uid {
            self.job_uid_ready()?;
            if let Some(p) = rw.iter().find(|p| **p != root && !inside(p, &root)) {
                return Err(refuse(code::BAD_ARGS, format!("a job with its own uid writes only its job root, not {}", p.display())));
            }
        }
        // Exactly two fds, or exactly three with `stdin` (SE21): a fixed,
        // checked relay. The third must be the read end of a pipe; root
        // never reads from it, it only becomes systemd-run's stdin, which
        // `--pipe` hands to the unit.
        let (out, err, input) = if s.stdin {
            let [out, err, input]: [OwnedFd; 3] =
                fds.try_into().map_err(|_| refuse(code::BAD_ARGS, "a stdin start needs exactly the job's stdout, stderr and stdin pipe"))?;
            check_stdin_pipe(&input)?;
            (out, err, Some(input))
        } else {
            let [out, err]: [OwnedFd; 2] = fds.try_into().map_err(|_| refuse(code::BAD_ARGS, "start needs exactly the job's stdout and stderr"))?;
            (out, err, None)
        };
        // The node's ask, narrowed by a tenant's share (V65): root never
        // widens what the node asked, and a tenant never gets more than
        // its line in servers.toml.
        let asked = if s.network_none {
            Network::None
        } else if s.no_lan {
            Network::NoLan
        } else {
            Network::On
        };
        // Root reads the slot's line itself, so a node process can never
        // get an owner- or own-shaped unit for a team server (SB-A1).
        let entry = if s.tenant == OWNER_SLOT { None } else { Some(tenant_entry(&self.paths.config_dir, s.tenant)?) };
        let network = entry.as_ref().map_or(asked, |e| asked.min(e.network));
        // 0.46.14: dummy interfaces only in a job's own namespace (`none`),
        // and only as the rules say (both ends check them).
        if !s.netns_dummies.is_empty() {
            if !s.network_none || network != Network::None {
                return Err(refuse(
                    code::BAD_ARGS,
                    "netns_dummies go only with network_none (the job's own namespace)",
                ));
            }
            k2_node_proto::jobnet::check(&k2_node_proto::jobnet::JobNet {
                mode: k2_node_proto::jobnet::JobNetMode::None,
                dummies: s.netns_dummies.clone(),
            })
            .map_err(|e| refuse(code::BAD_ARGS, format!("netns_dummies: {e}")))?;
        }
        let restrict_userns = team_unit(s.tenant, entry.as_ref().map(|e| e.trust));
        // 0.46.18: `--userns` is the node owner's own server's alone, never
        // a tenant's, whatever its trust (root decides; the node only asks).
        userns_slot_check(s.userns, s.tenant)?;
        no_addr_filter_check(s.no_addr_filter, s.userns, network, s.netns_dummies.len())?;
        let v = systemd();
        // 0.46.18: on a kernel that restricts user namespaces for
        // unconfined processes, a `--userns` unit runs under K2's profile
        // that allows them (loaded now if it isn't); without it the start
        // is refused, never run without the namespace it was granted.
        // 0.46.19: where the kernel also restricts unprivileged profile
        // changes, the profile can't work (it's stacked on unconfined):
        // refused, with why, before anything is written or loaded.
        if cfg!(target_os = "linux") && super::apparmor::userns_blocked(s.userns, super::apparmor::kernel_restricts(), super::apparmor::kernel_restricts_unconfined()) {
            return Err(refuse(k2_node_proto::userns::codes::USERNS_BLOCKED_BY_APPARMOR, super::apparmor::blocked_by_unconfined_restriction()));
        }
        let apparmor_profile = if cfg!(target_os = "linux") && super::apparmor::needs_profile(s.userns, super::apparmor::kernel_restricts()) {
            // Counted before it loads, so a release between the two never
            // unloads it under this unit (one lock for all of it).
            let mut live = super::apparmor::live().lock().unwrap_or_else(|e| e.into_inner());
            live.start(&unit);
            if let Err(e) = super::apparmor::ensure_loaded() {
                if live.end(&unit) {
                    let _ = super::apparmor::unload_and_remove();
                }
                return Err(refuse(k2_node_proto::userns::codes::USERNS_BLOCKED_BY_APPARMOR, super::apparmor::unavailable(&e)));
            }
            Some(super::apparmor::PROFILE.to_string())
        } else {
            None
        };
        if s.tenant != OWNER_SLOT && v < MIN_SYSTEMD_TENANT {
            return Err(refuse(share::codes::TENANT_WALL_MISSING, format!("systemd {v} is older than {MIN_SYSTEMD_TENANT}: no tenant jobs here")));
        }
        let mut plan = UnitPlan {
            unit: unit.clone(),
            job_uid: ids.uid,
            group_gid: ids.gid,
            root,
            rw,
            gone: self.gone_for(s.tenant),
            network,
            mem_bytes: s.mem_bytes,
            cpu_millis: s.cpu_millis,
            cpu_weight: s.cpu_weight.map(|w| w.clamp(CPU_WEIGHT_MIN, CPU_WEIGHT_MAX)),
            stop_grace_secs: s.stop_grace_secs,
            binary: self.paths.binary.clone(),
            slice: slice_name(s.tenant),
            protect_proc: v >= MIN_SYSTEMD_PROTECT_PROC,
            private_ipc: v >= MIN_SYSTEMD_PRIVATE_IPC,
            lan_extra: if network == Network::NoLan { lan_deny_extra() } else { Vec::new() },
            no_core: s.stdin,
            restrict_userns,
            userns: s.userns,
            own_userns: !s.userns && self.own_userns_ready(),
            no_addr_filter: s.no_addr_filter,
            syscall_errno: v >= MIN_SYSTEMD_PROTECT_PROC,
            apparmor_profile,
            runtime_max_secs: runtime_max(s.max_secs),
            gpu: None,
            netns: None,
            allow_ips: s.netns_dummies.iter().map(|d| d.addr.clone()).collect(),
            fixed_src_mount: s.fixed_src_mount,
        };
        {
            let mut g = starting().lock().unwrap_or_else(|e| e.into_inner());
            if !g.insert(unit.clone()) {
                return Err(refuse(code::BUSY, format!("{unit} is already starting")));
            }
        }
        // C2: a uid of the slot's pool, proven empty, and the tree handed to
        // it, before the unit exists. A refusal fails the start; the job
        // never falls back to the slot's shared uid.
        let mut uid_index = None;
        let mut netns: Option<String> = None;
        let r = (|| {
            // GPU jobs: root's device, leased before the unit exists; never
            // a start without it.
            if let Some(ask) = &s.gpu {
                plan.gpu = Some(self.gpu_for_start(s.tenant, ask, &unit)?);
            }
            // 0.46.14: the job's own namespace with its dummy interfaces,
            // made before the unit exists (namespaces whose unit is gone
            // go first). Never a start without it.
            if !s.netns_dummies.is_empty() {
                let gone = super::netns::sweep();
                if !gone.is_empty() {
                    crate::nlog!(
                        "job network namespaces: removed {} left by units that are gone",
                        gone.len()
                    );
                }
                let name = super::netns::netns_name(&unit)
                    .ok_or_else(|| refuse(code::BAD_ARGS, NOT_A_JOB_UNIT))?;
                let path = super::netns::make(&name, &s.netns_dummies).map_err(|e| {
                    refuse(
                        k2_node_proto::jobnet::codes::JOB_NETWORK_UNAVAILABLE,
                        format!("the job's network namespace: {e}"),
                    )
                })?;
                plan.netns = Some(path);
                netns = Some(name);
            }
            if s.job_uid {
                let (index, uid) = self.job_uid_lease(s.tenant, &ids, &unit, &plan.root)?;
                uid_index = Some(index);
                self.job_uid_take_tree(&plan.root, uid, ids.gid)?;
                plan.job_uid = uid;
            }
            self.spawn_unit(&plan, &unit, out, err, input)
        })();
        // M8.1: the start is over (the unit exists and is live, or it
        // failed): its pool index is no longer in flight.
        if let Some(i) = uid_index {
            super::jobpool::lease_started(s.tenant, i);
        }
        let gpu = plan.gpu.as_ref().map(|g| g.pci.clone());
        if r.is_err() && plan.apparmor_profile.is_some() {
            // Never started: it holds no profile.
            userns_unit_ended(&unit);
        }
        if r.is_err() {
            if let Some(pci) = &gpu {
                self.release_gpu_lease(pci, &unit);
            }
            if let Some(n) = &netns {
                let _ = super::netns::remove(n);
            }
        }
        starting().lock().unwrap_or_else(|e| e.into_inner()).remove(&unit);
        let _ = self.audit().append(
            super::store::AuditEntry {
                event: "job".into(),
                // `stdin` only says a secret-env pipe was relayed; root never
                // sees what is in it.
                detail: json!({"unit": unit, "tenant": s.tenant, "network": network.as_str(), "ok": r.is_ok(), "stdin": s.stdin, "restrict_namespaces": restrict_userns, "userns": s.userns, "job_uid": uid_index, "gpu": gpu, "netns": netns, "netns_dummies": s.netns_dummies.iter().map(|d| d.line()).collect::<Vec<_>>()}),
                ..Default::default()
            },
            self.now(),
        );
        r.map(|_| (unit, uid_index, gpu, netns))
    }

    fn spawn_unit(&self, plan: &UnitPlan, unit: &str, out: OwnedFd, err: OwnedFd, input: Option<OwnedFd>) -> Result<(), AdminRefusal> {
        // A leftover unit of the same name (a node restart) goes first, but
        // only once its command is over: a start never stops a running job
        // (V48). The name carries the slot, so it's never another slot's.
        if let Ok(st) = unit_status(unit) {
            if st.loaded {
                if !st.ended() {
                    return Err(refuse(code::FAILED, format!("{unit} is still running; it isn't started twice")));
                }
                let _ = systemctl(&["stop", unit]);
                let _ = systemctl(&["reset-failed", unit]);
            }
        }
        let argv = systemd_run_argv(plan);
        let prog = find_program("systemd-run").ok_or_else(|| refuse(code::NOT_CONFIGURED, "systemd-run not found"))?;
        // systemd-run's own errors (a property it can't parse, a refused
        // D-Bus call) go to its stderr, which is the job's: the node writes
        // them into the job's log when the start fails
        // (`node::run::start_refusal_text`). Console, never the journal.
        let mut child = std::process::Command::new(prog)
            .args(&argv[1..])
            .env_clear()
            .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
            .env("SYSTEMD_LOG_TARGET", "console")
            .current_dir("/")
            .stdin(input.map(Stdio::from).unwrap_or_else(Stdio::null))
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err))
            .spawn()
            .map_err(|e| refuse(code::FAILED, format!("systemd-run: {e}")))?;
        // `--wait` keeps systemd-run until the unit is released; started
        // = the unit is loaded. A refused start ends systemd-run early.
        let t0 = Instant::now();
        let started = loop {
            if let Ok(Some(st)) = child.try_wait() {
                if !unit_status(unit).is_ok_and(|s| s.loaded) {
                    break Err(refuse(code::FAILED, format!("systemd-run ended before the job started ({st}); its message is in the job's log")));
                }
                break Ok(());
            }
            if unit_status(unit).is_ok_and(|s| s.loaded) {
                break Ok(());
            }
            if t0.elapsed() > Duration::from_secs(15) {
                let _ = child.kill();
                break Err(refuse(code::FAILED, "the job unit didn't appear within 15 s"));
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        // Reap systemd-run whenever it ends (no zombies in the executor).
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        started?;
        // 0.46.18: the job's own user namespace gets its limit (0) before
        // the shim runs anything (it waits for it). A unit whose limit
        // can't be set is stopped: never a job without it.
        if plan.own_userns && !plan.userns {
            if let Err(e) = set_job_userns_limit(unit, Duration::from_secs(15)) {
                let _ = systemctl(&["stop", unit]);
                return Err(refuse(code::FAILED, format!("the job's user-namespace limit: {e}; the unit was stopped")));
            }
        }
        Ok(())
    }

    /// `wall.enable` (Linux; operate at `policy` since 0.46.4, owner-approved
    /// before): what `sudo k2-node setup` does for the wall, for a node
    /// installed without it: the job user (no login, no home, its own
    /// group), a traverse-only ACL on the node home, and `jobs.toml`.
    /// k2-node picks it up when it restarts. With `"restart": true` the
    /// executor restarts it here, but only while a restart is owed (this
    /// call changed the wall files, or an earlier one did and its restart
    /// hasn't happened: the root-only [`WALL_RESTART_PENDING_FILE`]), and
    /// always through a settling drain, even with nothing running: control
    /// says `draining`, every running job ends, one node status write
    /// passes, the count is still 0, then the restart. Never past the drain
    /// limit: there it gives up and says so, and the restart stays owed.
    /// Turning the wall on never kills a job (A-H1 / B-M1, round 4 item 1).
    ///
    /// The owner's own choice stands (A-L2 / B-L8): after `setup
    /// --no-job-wall`, or with a job user other than `k2job`, the executor
    /// classes this verb privileged ([`wall_needs_owner`]); `approved` is
    /// then true and clears the opt-out.
    pub fn wall_enable(&self, args: &Value, cmd_id: &str, approved: bool) -> Result<Value, AdminRefusal> {
        super::exec::only_keys(args, &["restart"])?;
        let restart = match args.get("restart") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(refuse(code::BAD_ARGS, "restart is true or false")),
        };
        if self.platform.os() != "linux" {
            return Err(refuse(code::BAD_ARGS, "macOS walls jobs with Seatbelt on its own; nothing to enable"));
        }
        let job_user = read_jobs_file(&self.paths.config_dir).ok().flatten().map(|f| f.job_user).unwrap_or_else(|| DEFAULT_JOB_USER.to_string());
        let setup = self.platform.enable_job_wall(&self.paths, &self.node_user(), &job_user)?;
        if approved {
            let _ = std::fs::remove_file(self.paths.state_dir.join(WALL_OPT_OUT_FILE));
        }
        let pending_path = self.paths.state_dir.join(WALL_RESTART_PENDING_FILE);
        if setup.changed() {
            // Owed until a restart happens, across retries and executor restarts.
            crate::util::atomic_write(&pending_path, cmd_id.as_bytes(), 0o600).map_err(|x| refuse(code::FAILED, format!("restart-pending flag: {x}")))?;
        }
        let pending = pending_path.exists();
        let mut out = json!({
            "job_user": job_user,
            "created": setup.created_user,
            "changed": setup.changed(),
            "home_acl": setup.home_acl,
            "jobs": setup.jobs_msg,
            "restart_needed": "k2-node",
        });
        // The node's own word (its status file) only decides whether a
        // restart is still needed, never whether the wall exists.
        let walled_now = crate::status::read(&self.paths.layout().status()).is_ok_and(|s| s.wall == "job_user");
        if walled_now {
            // The node's word (status.json is the node user's) never clears
            // root's owed-restart flag: only a restart this executor made
            // does (round 5, item 1). No restart from here.
            out["restart_needed"] = Value::Null;
            out["restart_pending"] = pending.into();
            out["note"] = "k2-node says it already runs jobs behind the wall".into();
            return Ok(out);
        }
        out["restart_pending"] = pending.into();
        if !restart {
            return Ok(out);
        }
        if !setup.changed() && !pending {
            // Nothing owed: a repeat call never restarts the node again (B-M1).
            out["note"] = "the wall's files were already in place, so this call doesn't restart k2-node; it takes effect at the next update or an owner-approved restart".into();
            return Ok(out);
        }
        // Always the settling drain, even with nothing running now.
        let (_, running) = super::update::decide(self, false, true);
        let cmd_id = cmd_id.to_string();
        let opts = super::update::DrainOpts { give_up_at_limit: true, settle: true, stop_running: false };
        let r = super::update::run_decided(self, (super::update::Decision::Drain, running), opts, "wall.enable", &cmd_id.clone(), move |e| {
            // Control has said `draining` since before the last count, so
            // the node took nothing new; one more look all the same.
            let now_running = super::update::running_jobs(e);
            if now_running > 0 {
                return Err(refuse(code::BUSY, format!("{now_running} job(s) started meanwhile; k2-node wasn't restarted (ask again: the restart is still owed)")));
            }
            super::update::restart_marked(e, "wall.enable", &cmd_id, |e| e.platform.restart_unit("k2-node")).map_err(|x| refuse(code::FAILED, x))?;
            let _ = std::fs::remove_file(e.paths.state_dir.join(WALL_RESTART_PENDING_FILE));
            Ok(json!({"restarted": "k2-node"}))
        })?;
        out["restart"] = r;
        Ok(out)
    }
}

/// `<state>/wall-restart-pending`: `wall.enable` changed the wall's files
/// and k2-node hasn't restarted on them yet. Root-only; cleared by the
/// restart (or when the node already reports the wall).
pub const WALL_RESTART_PENDING_FILE: &str = "wall-restart-pending";

/// `<state>/job-wall-off`: the machine owner ran `setup --no-job-wall`.
/// Root-only (the admin state dir), so neither the owner's group nor its
/// agents can clear it; only an owner-approved `wall.enable` or a setup
/// without the flag does.
pub const WALL_OPT_OUT_FILE: &str = "job-wall-off";

/// `wall.enable` needs the owner's approval when the owner opted out of
/// the wall at the machine, or set a job user other than `k2job`.
pub fn wall_needs_owner(paths: &super::exec::ExecPaths) -> bool {
    paths.state_dir.join(WALL_OPT_OUT_FILE).exists()
        || read_jobs_file(&paths.config_dir).ok().flatten().is_some_and(|f| f.job_user != DEFAULT_JOB_USER)
}

/// What setting the wall up did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WallSetup {
    pub created_user: bool,
    /// `jobs.toml` was written with different content (or created).
    pub jobs_changed: bool,
    pub home_acl: String,
    pub jobs_msg: String,
}

impl WallSetup {
    /// Did this call change anything the node reads at start?
    pub fn changed(&self) -> bool {
        self.created_user || self.jobs_changed
    }
}

/// The root half of `wall.enable` on a real machine: the job user, the
/// home ACL, jobs.toml.
pub fn system_enable_job_wall(paths: &super::exec::ExecPaths, node_user: &str, user: &str) -> Result<WallSetup, AdminRefusal> {
    let fail = |e: String| refuse(code::FAILED, e);
    let mut created = false;
    if super::server::user_ids(user).is_none() {
        let nologin = ["/usr/sbin/nologin", "/sbin/nologin", "/usr/bin/nologin"].into_iter().find(|p| Path::new(p).exists()).unwrap_or("/bin/false");
        let useradd = find_program("useradd").ok_or_else(|| fail("useradd not found".into()))?;
        super::exec::run_fixed(
            &useradd.display().to_string(),
            &["--system", "--user-group", "--home-dir", "/nonexistent", "--no-create-home", "--shell", nologin, "--comment", concat!(product_name!(), " compute jobs"), user],
        )
        .map_err(fail)?;
        created = true;
    }
    let setfacl = find_program("setfacl").ok_or_else(|| refuse(code::NOT_CONFIGURED, "setfacl is missing: install the acl package, then try again"))?;
    let home = paths.home.display().to_string();
    super::exec::run_fixed(&setfacl.display().to_string(), &["-m", &format!("u:{user}:x"), &home]).map_err(fail)?;
    let before = read_jobs_file(&paths.config_dir).ok().flatten();
    let msg = write_jobs_file(&paths.config_dir, user, node_user).map_err(fail)?;
    let after = read_jobs_file(&paths.config_dir).ok().flatten();
    Ok(WallSetup { created_user: created, jobs_changed: before != after, home_acl: format!("u:{user}:x {home}"), jobs_msg: msg })
}

impl Executor {
    /// `homes.private` (owner-approved): chmod people's homes to owner-only.
    pub fn homes_private(&self, args: &Value) -> Result<Value, AdminRefusal> {
        super::exec::only_keys(args, &["homes"])?;
        let root = crate::wall::homes_root();
        let targets: Vec<PathBuf> = match args.get("homes") {
            None => crate::wall::open_homes_in(root).into_iter().map(|(p, _)| p).collect(),
            Some(v) => {
                let list = v.as_array().ok_or_else(|| refuse(code::BAD_ARGS, "homes is a list of paths"))?;
                let mut out = Vec::new();
                for h in list {
                    out.push(PathBuf::from(h.as_str().ok_or_else(|| refuse(code::BAD_ARGS, "homes is a list of paths"))?));
                }
                out
            }
        };
        let mut done = Vec::new();
        let mut errors = Vec::new();
        for h in &targets {
            match crate::wall::make_private(root, h) {
                Ok((was, now)) => done.push(json!({"home": h, "was": format!("{was:o}"), "now": format!("{now:o}")})),
                Err(e) => errors.push(json!({"home": h, "error": e})),
            }
        }
        if !errors.is_empty() && done.is_empty() {
            return Err(refuse(code::FAILED, format!("no home changed: {}", Value::Array(errors))));
        }
        Ok(json!({"made_private": done, "errors": errors}))
    }
}

#[cfg(test)]
mod needrestart_tests {
    use super::*;

    /// Only where needrestart is installed; written once, then left as is;
    /// rewritten when someone changed it.
    #[test]
    fn needrestart_is_told_to_leave_job_units_alone() {
        let d = crate::util::temp_dir("needrestart");
        let nr = d.join("needrestart");
        assert_eq!(keep_needrestart_off_job_units(&nr), Ok(false), "not installed: nothing written");
        assert!(!nr.exists(), "no folder made for a tool that isn't there");
        std::fs::create_dir_all(&nr).unwrap();
        assert_eq!(keep_needrestart_off_job_units(&nr), Ok(true));
        let p = nr.join(NEEDRESTART_DROPIN);
        let body = std::fs::read_to_string(&p).unwrap();
        assert!(body.contains("push @{$nrconf{blacklist_rc}}, qr(^k2job-);"), "{body}");
        assert!(body.lines().filter(|l| !l.starts_with('#')).count() == 1, "one Perl statement: {body}");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(keep_needrestart_off_job_units(&nr), Ok(false), "already there");
        std::fs::write(&p, "# edited\n").unwrap();
        assert_eq!(keep_needrestart_off_job_units(&nr), Ok(true), "put back");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), NEEDRESTART_CONF);
        // The unit names it matches are the job units' own.
        assert!(valid_unit("k2job-j1-g1.service"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan() -> UnitPlan {
        UnitPlan {
            unit: "k2job-j1-g1.service".into(),
            job_uid: 990,
            group_gid: 991,
            root: PathBuf::from("/var/lib/k2node/jobs/j1-g1"),
            rw: vec![PathBuf::from("/var/lib/k2node/cache/pk/target-1")],
            gone: vec![PathBuf::from("/var/lib/k2node/state"), PathBuf::from("/etc/k2-node")],
            network: Network::On,
            mem_bytes: Some(2 << 30),
            cpu_millis: Some(4000),
            cpu_weight: None,
            stop_grace_secs: 10,
            binary: PathBuf::from("/usr/local/libexec/k2-node"),
            slice: slice_name(0),
            protect_proc: false,
            private_ipc: false,
            lan_extra: Vec::new(),
            no_core: false,
            restrict_userns: false,
            userns: false,
            own_userns: true,
            no_addr_filter: false,
            syscall_errno: true,
            apparmor_profile: None,
            runtime_max_secs: None,
            gpu: None,
            netns: None,
            allow_ips: Vec::new(),
            fixed_src_mount: false,
        }
    }

    /// GPU jobs (0.46.11): a unit with no GPU is today's template, byte
    /// for byte (an owner who never turns GPU jobs on sees no change).
    #[test]
    fn a_unit_without_gpu_is_byte_identical() {
        let want: Vec<String> = [
            "systemd-run",
            "--unit=k2job-j1-g1.service",
            "--description=K2 compute job k2job-j1-g1",
            "--quiet",
            "--pipe",
            "--wait",
            "--slice=k2-jobs.slice",
            "--uid=990",
            "--gid=991",
            "--working-directory=/var/lib/k2node/jobs/j1-g1",
            // 0.46.18: the shim's syscall wall, and its own user namespace.
            "--setenv=K2_JOB_USERNS=deny-limit",
            "-p", "RemainAfterExit=yes",
            "-p", "KillMode=control-group",
            "-p", "OOMPolicy=stop",
            "-p", "UMask=0002",
            "-p", "NoNewPrivileges=yes",
            "-p", "ProtectSystem=strict",
            "-p", "ProtectHome=yes",
            "-p", "PrivateDevices=yes",
            "-p", "ProtectKernelTunables=yes",
            "-p", "ProtectKernelModules=yes",
            "-p", "ProtectKernelLogs=yes",
            "-p", "ProtectControlGroups=yes",
            "-p", "ProtectClock=yes",
            "-p", "RestrictSUIDSGID=yes",
            "-p", "RestrictRealtime=yes",
            "-p", "LockPersonality=yes",
            "-p", "TasksMax=8192",
            "-p", "LimitNOFILE=65536",
            "-p", "TemporaryFileSystem=/dev/shm:mode=1777",
            "-p", "RemoveIPC=yes",
            "-p", "RestrictNamespaces=~user",
            "-p", "PrivateUsers=yes",
            "-p", "SystemCallFilter=~bpf:EPERM perf_event_open:EPERM userfaultfd:EPERM keyctl:EPERM add_key:EPERM request_key:EPERM io_uring_setup:EPERM io_uring_enter:EPERM io_uring_register:EPERM kexec_load:EPERM kexec_file_load:EPERM init_module:EPERM finit_module:EPERM delete_module:EPERM open_by_handle_at:EPERM mount:EPERM umount:EPERM umount2:EPERM pivot_root:EPERM fsopen:EPERM fsconfig:EPERM fsmount:EPERM fspick:EPERM move_mount:EPERM open_tree:EPERM mount_setattr:EPERM setns:EPERM",
            "-p", "TimeoutStopSec=10",
            "-p", "BindPaths=/var/lib/k2node/jobs/j1-g1/tmp:/tmp /var/lib/k2node/jobs/j1-g1/var-tmp:/var/tmp",
            "-p", "ReadWritePaths=/var/lib/k2node/jobs/j1-g1 /var/lib/k2node/cache/pk/target-1",
            "-p", "InaccessiblePaths=-/var/lib/k2node/state -/etc/k2-node",
            "-p", "MemoryHigh=1932735283",
            "-p", "MemoryMax=2147483648",
            "-p", "MemorySwapMax=0",
            "-p", "CPUQuota=400%",
            "--",
            "/usr/local/libexec/k2-node",
            "job-exec",
            "/var/lib/k2node/jobs/j1-g1/exec/exec.json",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(systemd_run_argv(&plan()), want);
    }

    /// 0.47.6: with the fixed checkout mount the unit gets its own tmpfs at
    /// /work and the job's `src` bound at /work/src beside its tmp binds;
    /// without it the argv is today's, byte for byte.
    #[test]
    fn the_fixed_src_mount_binds_src_at_work_src_on_its_own_tmpfs() {
        let plain = systemd_run_argv(&plan());
        assert!(!plain.iter().any(|x| x.contains("/work")), "without it: no /work at all: {plain:?}");
        let mut p = plan();
        p.fixed_src_mount = true;
        let a = systemd_run_argv(&p);
        let tmpfs = "TemporaryFileSystem=/work:mode=0755".to_string();
        let binds = "BindPaths=/var/lib/k2node/jobs/j1-g1/tmp:/tmp /var/lib/k2node/jobs/j1-g1/var-tmp:/var/tmp /var/lib/k2node/jobs/j1-g1/src:/work/src".to_string();
        assert!(a.contains(&tmpfs) && a.contains(&binds), "{a:?}");
        assert!(a.iter().any(|x| x == "ProtectSystem=strict"), "still a read-only /");
        // Nothing else moves: the same argv but for these two.
        let mut back: Vec<String> = Vec::new();
        let mut i = 0;
        while i < a.len() {
            if a[i] == "-p" && a.get(i + 1) == Some(&tmpfs) {
                i += 2;
                continue;
            }
            back.push(if a[i] == binds { "BindPaths=/var/lib/k2node/jobs/j1-g1/tmp:/tmp /var/lib/k2node/jobs/j1-g1/var-tmp:/var/tmp".to_string() } else { a[i].clone() });
            i += 1;
        }
        assert_eq!(back, plain);
    }

    /// 0.47.6: `fixed_src_mount` is on the wire only when true (an older
    /// executor's start and `Ready` are byte for byte today's), and an
    /// older one's JSON reads as false.
    #[test]
    fn fixed_src_mount_is_absent_unless_asked_and_reads_false_from_an_older_end() {
        let s = JobStart { key: "k".into(), root: "/r".into(), rw: vec![], network_none: false, mem_bytes: None, cpu_millis: None, stop_grace_secs: 1, tenant: 0, no_lan: false, stdin: false, max_secs: None, job_uid: false, gpu: None, cpu_weight: None, netns_dummies: vec![], userns: false, no_addr_filter: false, fixed_src_mount: false };
        let plain = serde_json::to_value(&s).unwrap();
        assert!(plain.get("fixed_src_mount").is_none(), "{plain}");
        assert_eq!(serde_json::from_value::<JobStart>(plain).unwrap(), s);
        let on = serde_json::to_value(JobStart { fixed_src_mount: true, ..s }).unwrap();
        assert_eq!(on["fixed_src_mount"], true);
        let old: JobAnswer = serde_json::from_str(r#"{"answer":"ready","job_user":"k2job","stdin":true}"#).unwrap();
        assert!(matches!(old, JobAnswer::Ready { fixed_src_mount: false, .. }));
        let r = JobAnswer::Ready { job_user: "k2job".into(), stdin: true, job_uid: false, gpus: vec![], gpu_usage: false, gens_wall: false, cpu_weight: false, netns: false, userns: false, fixed_src_mount: true, microvm: None };
        assert_eq!(serde_json::to_value(&r).unwrap()["fixed_src_mount"], true);
    }

    /// R2 (§4.4.4): a `--cpus 4+8` unit gets `CPUQuota` at the burst and a
    /// `CPUWeight` from its guarantee; root never writes a weight outside
    /// systemd's range. A start without a weight is today's unit.
    #[test]
    fn a_burst_unit_has_its_quota_at_the_burst_and_a_weight() {
        let mut p = plan();
        p.cpu_millis = Some(8000);
        p.cpu_weight = Some(job_cpu_weight(4000));
        let a = systemd_run_argv(&p);
        let props: Vec<&String> = a.iter().filter(|x| x.starts_with("CPU")).collect();
        assert_eq!(props, ["CPUQuota=800%", "CPUWeight=400"], "{a:?}");
        p.cpu_weight = Some(50_000);
        assert!(systemd_run_argv(&p).iter().any(|x| x == "CPUWeight=10000"), "clamped to systemd's range");
        p.cpu_weight = None;
        assert!(!systemd_run_argv(&p).iter().any(|x| x.starts_with("CPUWeight")));
        // The weight: 100 per guaranteed core, whatever the tier.
        assert_eq!(job_cpu_weight(4000), 400);
        assert_eq!(job_cpu_weight(2000), 200);
        assert_eq!(job_cpu_weight(500), 50);
        assert_eq!(job_cpu_weight(1), 1, "never 0");
        assert_eq!(job_cpu_weight(1_024_000), 10_000);
        // The wire: absent unless asked; an older executor's Ready says no.
        let s = JobStart { key: "k".into(), root: "/r".into(), rw: vec![], network_none: false, mem_bytes: None, cpu_millis: Some(8000), stop_grace_secs: 1, tenant: 0, no_lan: false, stdin: false, max_secs: None, job_uid: false, gpu: None, cpu_weight: Some(400), netns_dummies: vec![], userns: false, no_addr_filter: false, fixed_src_mount: false };
        assert!(serde_json::to_string(&JobOp::Start(s.clone())).unwrap().contains(r#""cpu_weight":400"#));
        let none = JobStart { cpu_weight: None, ..s };
        assert!(!serde_json::to_string(&JobOp::Start(none)).unwrap().contains("cpu_weight"));
        let old: JobAnswer = serde_json::from_str(r#"{"answer":"ready","job_user":"k2job","stdin":true,"gpu_usage":true}"#).unwrap();
        assert!(matches!(old, JobAnswer::Ready { cpu_weight: false, .. }));
    }

    fn gpu_unit(mode: super::super::gpu::DeviceMode) -> super::super::gpu::GpuUnit {
        super::super::gpu::GpuUnit {
            pci: "0000:c4:00.0".into(),
            vendor: "amd".into(),
            render: PathBuf::from("/dev/dri/renderD128"),
            group: None,
            mode,
            hide: vec![PathBuf::from("/dev/dri/card1"), PathBuf::from("/dev/dri/renderD129"), PathBuf::from("/dev/kfd")],
        }
    }

    /// GPU jobs (0.46.11): a GPU unit gets the leased render node only: in
    /// its private /dev (primary) and its device cgroup, with root's
    /// `K2_GPU_*`; no card node, no other render node, no `/dev/kfd`, and
    /// nothing else of the template changes. The fallback swaps
    /// `PrivateDevices=yes` for the explicit policy.
    #[test]
    fn a_gpu_unit_binds_only_its_leased_render_node() {
        use super::super::gpu::DeviceMode;
        let plain = systemd_run_argv(&plan());
        let mut p = plan();
        p.gpu = Some(gpu_unit(DeviceMode::BindPaths));
        let a = systemd_run_argv(&p);
        for want in [
            "BindPaths=/dev/dri/renderD128",
            "DeviceAllow=/dev/dri/renderD128 rw",
            "PrivateDevices=yes",
            "--setenv=K2_GPU_RENDER=/dev/dri/renderD128",
            "--setenv=K2_GPU_VENDOR=amd",
            "--setenv=K2_GPU_PCI=0000:c4:00.0",
            "--setenv=XDG_RUNTIME_DIR=/var/lib/k2node/jobs/j1-g1/run",
        ] {
            assert!(a.iter().any(|x| x == want), "{want} missing: {a:?}");
        }
        let devs: Vec<&String> = a.iter().filter(|x| x.contains("/dev/")).filter(|x| !x.starts_with("TemporaryFileSystem=/dev/shm")).collect();
        assert!(devs.iter().all(|x| x.contains("/dev/dri/renderD128") && !x.contains("card") && !x.contains("kfd")), "{devs:?}");
        let i = a.iter().position(|x| x == "--").unwrap();
        assert!(a.iter().position(|x| x.starts_with("--setenv=")).unwrap() < i, "systemd-run's own flags come before the command");
        let mut b = a.clone();
        b.retain(|x| !x.starts_with("--setenv=K2_GPU_") && !x.starts_with("--setenv=XDG_RUNTIME_DIR=") && !x.starts_with("BindPaths=/dev/") && !x.starts_with("DeviceAllow=") && x != "-p");
        let mut c = plain.clone();
        c.retain(|x| x != "-p");
        assert_eq!(b, c, "only the GPU lines differ");
        // The fallback (DevicePolicy).
        p.gpu = Some(gpu_unit(DeviceMode::DevicePolicy));
        let f = systemd_run_argv(&p);
        assert!(f.iter().any(|x| x == "PrivateDevices=no") && !f.iter().any(|x| x == "PrivateDevices=yes"), "{f:?}");
        assert!(f.iter().any(|x| x == "DevicePolicy=closed"));
        assert!(f.iter().any(|x| x == "InaccessiblePaths=-/dev/dri/card1 -/dev/dri/renderD129 -/dev/kfd"));
        assert!(!f.iter().any(|x| x.starts_with("BindPaths=/dev/")));
        let allows: Vec<&String> = f.iter().filter(|x| x.starts_with("DeviceAllow=")).collect();
        assert!(allows.iter().any(|x| *x == "DeviceAllow=/dev/dri/renderD128 rw"));
        assert!(allows.iter().all(|x| !x.contains("card") && !x.contains("kfd") && !x.contains("renderD129")), "{allows:?}");
    }

    /// C11: a node's time limit becomes the unit's `RuntimeMaxSec` (+ the
    /// slack, capped at 7 days, an integer); none from an older node.
    #[test]
    fn the_unit_carries_the_jobs_time_limit() {
        assert_eq!(runtime_max(Some(600)), Some(660));
        assert_eq!(runtime_max(Some(u64::MAX)), Some(RUNTIME_MAX_CAP_SECS));
        assert_eq!(runtime_max(Some(0)), None);
        assert_eq!(runtime_max(None), None);
        let mut p = plan();
        assert!(!systemd_run_argv(&p).iter().any(|a| a.starts_with("RuntimeMaxSec")), "an older node's start: no limit");
        p.runtime_max_secs = runtime_max(Some(3600));
        let argv = systemd_run_argv(&p);
        assert!(argv.iter().any(|a| a == "RuntimeMaxSec=3660"), "{argv:?}");
        let old: JobStart = serde_json::from_str(r#"{"key":"j-g1","root":"/r","rw":[],"network_none":false,"mem_bytes":null,"cpu_millis":null,"stop_grace_secs":10}"#).unwrap();
        assert_eq!(old.max_secs, None);
    }

    /// SB-A1: a team tenant's unit can't make user or network namespaces;
    /// the owner's and an `own` tenant's units are unchanged (Chromium's
    /// sandbox), and only that one property differs.
    #[test]
    fn only_a_team_tenant_unit_restricts_namespaces() {
        assert!(!team_unit(OWNER_SLOT, None), "owner");
        assert!(!team_unit(OWNER_SLOT, Some(share::Trust::Team)), "slot 0 is always the owner");
        assert!(!team_unit(2, Some(share::Trust::Own)), "own-trust server");
        assert!(team_unit(2, Some(share::Trust::Team)), "team server");
        assert!(team_unit(2, None), "a tenant with no known trust fails closed");
        // 0.46.18: an owner's unit makes no user namespaces either (no
        // `--userns`); a team tenant's also no network namespaces.
        let plain = systemd_run_argv(&plan());
        let ns: Vec<&String> = plain.iter().filter(|x| x.starts_with("RestrictNamespaces")).collect();
        assert_eq!(ns, [RESTRICT_USER_NAMESPACES], "owner unit: {plain:?}");
        let mut p = plan();
        p.restrict_userns = true;
        let a = systemd_run_argv(&p);
        let ns: Vec<&String> = a.iter().filter(|x| x.starts_with("RestrictNamespaces")).collect();
        assert_eq!(ns, [TEAM_RESTRICT_NAMESPACES], "one line, the team's: {a:?}");
        let i = a.iter().position(|x| x == "RestrictNamespaces=~user net").unwrap();
        assert_eq!(a[i - 1], "-p", "passed as a unit property");
        let mut b = a.clone();
        b.retain(|x| x != TEAM_RESTRICT_NAMESPACES && x != "-p");
        let mut c = plain.clone();
        c.retain(|x| x != RESTRICT_USER_NAMESPACES && x != "-p");
        assert_eq!(b, c, "only RestrictNamespaces differs");
        assert!(WALL_SELFTEST_SCRIPT.contains("! unshare -U true"), "the self-test proves the limit holds");
        assert!(WALL_SELFTEST_SCRIPT.contains("command -v unshare"), "a missing unshare fails the self-test");
        assert!(TENANT_TOOLS.contains(&"unshare"));
    }

    /// 0.46.19 (job 8e7a4e88 on a 0.46.18 node): systemd publishes MainPID
    /// at the fork, before `PrivateUsers=yes` exists, so the first looks
    /// see the machine's namespace. Root waits through them (reading
    /// MainPID again each time) until the namespace is the job's own, or
    /// the unit ends; a namespace that never comes fails closed.
    #[test]
    fn root_waits_for_the_jobs_own_namespace_and_fails_closed() {
        use std::collections::VecDeque;
        let poll = Duration::from_millis(1);
        let run = |looks: Vec<MainNs<u32>>, timeout: Duration| {
            let mut q: VecDeque<MainNs<u32>> = looks.into();
            let mut n = 0;
            let r = wait_own_userns("k2job-t-g1.service", timeout, poll, || {
                n += 1;
                Ok(q.pop_front().unwrap_or(MainNs::Host(42)))
            });
            (r, n)
        };
        // No MainPID yet, then the machine's namespace twice, then its own.
        let (r, n) = run(vec![MainNs::NotYet("no main process".into()), MainNs::Host(42), MainNs::Host(42), MainNs::Own(7)], Duration::from_secs(5));
        assert_eq!(r, Ok(OwnNs::Ready(7)));
        assert_eq!(n, 4, "every look until its own namespace");
        // A main process that went (another pid next look), then its own.
        let (r, _) = run(vec![MainNs::Host(41), MainNs::NotYet("open /proc/41/ns/user: ENOENT".into()), MainNs::Own(9)], Duration::from_secs(5));
        assert_eq!(r, Ok(OwnNs::Ready(9)));
        // The unit ended first: nothing to set.
        let (r, _) = run(vec![MainNs::Host(42), MainNs::Ended], Duration::from_secs(5));
        assert_eq!(r, Ok(OwnNs::Ended));
        // The machine's namespace forever: an error, never a pass.
        let (r, n) = run(vec![], Duration::from_millis(30));
        let e = r.unwrap_err();
        assert!(e.contains("process 42 is still in the machine's own user namespace") && e.contains("30ms"), "{e}");
        assert!(n > 1, "it kept looking: {n}");
        // No main process forever: the same.
        let (r, _) = run((0..10_000).map(|_| MainNs::NotYet("k2job-t-g1.service has no main process".into())).collect(), Duration::from_millis(30));
        assert!(r.unwrap_err().contains("has no main process"));
        // A look that fails (systemctl itself) stops at once.
        let e = wait_own_userns::<u32>("u", Duration::from_secs(5), poll, || Err("systemctl: gone".into())).unwrap_err();
        assert_eq!(e, "systemctl: gone");
        // "Ended" only after a start: a loaded unit whose start job hasn't
        // run yet is inactive too, and root keeps waiting for it.
        let queued = parse_show("LoadState=loaded\nActiveState=inactive\nSubState=dead\nResult=success\nExecMainCode=0\nExecMainStatus=0\n");
        assert!(queued.ended(), "what UnitStatus::ended alone says");
        assert!(!ended_after_start(&queued, "0\n"));
        assert!(!ended_after_start(&queued, ""), "unreadable: not started");
        assert!(ended_after_start(&queued, "123456789\n"), "inactive again after it ran");
        let exited = parse_show("LoadState=loaded\nActiveState=active\nSubState=exited\nResult=success\nExecMainCode=1\nExecMainStatus=0\n");
        assert!(ended_after_start(&exited, "123456789"));
        let running = parse_show("LoadState=loaded\nActiveState=active\nSubState=running\nResult=success\nExecMainCode=0\nExecMainStatus=0\n");
        assert!(!ended_after_start(&running, "123456789"));
        let failed = parse_show("LoadState=loaded\nActiveState=failed\nSubState=failed\nResult=exit-code\nExecMainCode=1\nExecMainStatus=3\n");
        assert!(ended_after_start(&failed, "0"));
        let gone = parse_show("LoadState=not-found\nActiveState=inactive\nSubState=dead\nResult=success\nExecMainCode=0\nExecMainStatus=0\n");
        assert!(ended_after_start(&gone, ""));
    }

    /// 0.46.18 `--userns` (the owner's slot only): no namespace rules, no
    /// namespace of its own, the shim told so; the denylist and
    /// `LockPersonality` stay. Without systemd ≥ 247 the denylist has no
    /// errno (systemd kills instead); without a namespace systemd can
    /// make, the shim isn't told to wait for a limit.
    #[test]
    fn a_userns_unit_skips_only_the_namespace_rules() {
        let plain = systemd_run_argv(&plan());
        let mut p = plan();
        p.userns = true;
        let a = systemd_run_argv(&p);
        assert!(a.iter().any(|x| x == "--setenv=K2_JOB_USERNS=allow"), "{a:?}");
        for gone in ["RestrictNamespaces", "PrivateUsers"] {
            assert!(!a.iter().any(|x| x.starts_with(gone)), "{gone}: {a:?}");
        }
        let f: Vec<&String> = a.iter().filter(|x| x.starts_with("SystemCallFilter=")).collect();
        assert_eq!(f.len(), 1, "{a:?}");
        assert!(!f[0].contains("setns") && f[0].contains("bpf:EPERM") && f[0].contains("keyctl:EPERM"), "{f:?}");
        for n in ["mount:EPERM", "umount2:EPERM", "pivot_root:EPERM", "fsopen:EPERM", "move_mount:EPERM"] {
            assert!(!f[0].split([' ', '~']).any(|w| w == n), "--userns may mount in its own namespace: {n}: {f:?}");
        }
        assert!(a.iter().any(|x| x == "LockPersonality=yes") && a.iter().any(|x| x == "NoNewPrivileges=yes"));
        assert!(plain.iter().any(|x| x.starts_with("SystemCallFilter=") && x.contains("setns:EPERM")), "{plain:?}");
        let mut old = plan();
        old.syscall_errno = false;
        let o = systemd_run_argv(&old);
        assert!(o.iter().any(|x| x.starts_with("SystemCallFilter=~bpf perf_event_open") && x.ends_with(" setns")), "{o:?}");
        let mut no_ns = plan();
        no_ns.own_userns = false;
        let n = systemd_run_argv(&no_ns);
        assert!(n.iter().any(|x| x == "--setenv=K2_JOB_USERNS=deny"), "{n:?}");
        assert!(!n.iter().any(|x| x == "PrivateUsers=yes") && n.iter().any(|x| x == RESTRICT_USER_NAMESPACES), "{n:?}");
        assert!(own_uid_map("         0     990          1\n       990     990          1\n"));
        assert!(!own_uid_map("         0          0 4294967295\n"));
        assert!(!own_uid_map(""));
        // A team tenant's unit: its one namespace line, the whole denylist
        // (setns too), and the shim told to deny, exactly like an owner's
        // job without --userns.
        let mut team = plan();
        team.restrict_userns = true;
        team.slice = slice_name(1);
        let t = systemd_run_argv(&team);
        assert!(t.iter().any(|x| x == TEAM_RESTRICT_NAMESPACES) && !t.iter().any(|x| x == RESTRICT_USER_NAMESPACES), "{t:?}");
        assert!(t.iter().any(|x| x == "--setenv=K2_JOB_USERNS=deny-limit"), "{t:?}");
        assert!(t.iter().any(|x| x == "PrivateUsers=yes") && plain.iter().any(|x| x == "PrivateUsers=yes"), "team and own jobs: a namespace of their own");
        let tf: Vec<&String> = t.iter().filter(|x| x.starts_with("SystemCallFilter=")).collect();
        let pf: Vec<&String> = plain.iter().filter(|x| x.starts_with("SystemCallFilter=")).collect();
        assert_eq!(tf, pf, "the same denylist for team and own jobs");
        for n in crate::jobsec::DENIED.iter().chain(crate::jobsec::DENIED_UNLESS_USERNS) {
            assert!(tf[0].contains(&format!("{n}:EPERM")), "{n}: {tf:?}");
        }
        // Ubuntu 23.10+: a --userns unit names K2's profile; nothing else does.
        assert!(!a.iter().chain(&plain).any(|x| x.starts_with("AppArmorProfile")), "{a:?}");
        let mut aa = plan();
        aa.userns = true;
        aa.apparmor_profile = Some(super::super::apparmor::PROFILE.into());
        assert!(systemd_run_argv(&aa).iter().any(|x| x == "AppArmorProfile=k2-job-userns"));
        aa.userns = false;
        assert!(!systemd_run_argv(&aa).iter().any(|x| x.starts_with("AppArmorProfile")), "never without --userns");
        // Root's slot check: the owner's slot only.
        assert!(userns_slot_check(true, OWNER_SLOT).is_ok());
        assert!(userns_slot_check(false, 3).is_ok());
        for slot in 1..=7 {
            let e = userns_slot_check(true, slot).unwrap_err();
            assert_eq!(e.code, k2_node_proto::userns::codes::USERNS_OWNER_ONLY, "slot {slot}");
        }
        // --no-addr-filter: only with --userns at network none, no dummies.
        assert!(no_addr_filter_check(false, false, Network::On, 0).is_ok());
        assert!(no_addr_filter_check(true, true, Network::None, 0).is_ok());
        for (u, n, d) in [(false, Network::None, 0), (true, Network::NoLan, 0), (true, Network::On, 0), (true, Network::None, 1)] {
            let e = no_addr_filter_check(true, u, n, d).unwrap_err();
            assert_eq!(e.code, k2_node_proto::userns::codes::NO_ADDR_FILTER_INVALID, "{u} {n:?} {d}");
        }
        // In the unit: no address filter, the namespace stays, the shim told.
        let mut p = plan();
        p.userns = true;
        p.network = Network::None;
        let filtered = systemd_run_argv(&p);
        assert!(filtered.iter().any(|x| x == "IPAddressDeny=any"), "{filtered:?}");
        p.no_addr_filter = true;
        let a = systemd_run_argv(&p);
        assert!(!a.iter().any(|x| x.starts_with("IPAddressDeny") || x.starts_with("IPAddressAllow")), "{a:?}");
        assert!(a.iter().any(|x| x == "PrivateNetwork=yes"), "the namespace stays: {a:?}");
        assert!(a.iter().any(|x| x == "--setenv=K2_JOB_NET=lo-only"), "{a:?}");
        assert!(!filtered.iter().any(|x| x.starts_with("--setenv=K2_JOB_NET")), "{filtered:?}");
        // The wire: absent unless asked.
        let s = JobStart { key: "k".into(), root: "/r".into(), rw: vec![], network_none: false, mem_bytes: None, cpu_millis: None, stop_grace_secs: 1, tenant: 0, no_lan: false, stdin: false, max_secs: None, job_uid: false, gpu: None, cpu_weight: None, netns_dummies: vec![], userns: false, no_addr_filter: false, fixed_src_mount: false };
        assert!(!serde_json::to_string(&s).unwrap().contains("userns"));
        let u = JobStart { userns: true, ..s };
        let t = serde_json::to_string(&JobOp::Start(u.clone())).unwrap();
        assert!(t.contains(r#""userns":true"#), "{t}");
        assert_eq!(serde_json::from_str::<JobOp>(&t).unwrap(), JobOp::Start(u));
    }

    /// SE22: a secret-env unit gets `LimitCORE=0`; every other unit's
    /// template is unchanged.
    #[test]
    fn a_stdin_unit_gets_no_core_dumps() {
        let plain = systemd_run_argv(&plan());
        assert!(!plain.iter().any(|x| x.starts_with("LimitCORE")));
        let mut p = plan();
        p.no_core = true;
        let a = systemd_run_argv(&p);
        assert!(a.iter().any(|x| x == "LimitCORE=0"), "{a:?}");
        let mut b = a.clone();
        b.retain(|x| x != "LimitCORE=0" && x != "-p");
        let mut c = plain.clone();
        c.retain(|x| x != "-p");
        assert_eq!(b, c, "only LimitCORE differs");
    }

    /// SE21: only the read end of a pipe passes as the stdin fd.
    #[test]
    fn the_stdin_fd_must_be_a_pipes_read_end() {
        let (r, w) = std::io::pipe().unwrap();
        check_stdin_pipe(&OwnedFd::from(r)).expect("read end");
        assert_eq!(check_stdin_pipe(&OwnedFd::from(w)).expect_err("write end").code, code::BAD_ARGS);
        let d = crate::util::temp_dir("stdin-fd");
        let f = std::fs::File::create(d.join("f")).unwrap();
        assert_eq!(check_stdin_pipe(&OwnedFd::from(f)).expect_err("a file").code, code::BAD_ARGS);
        let f = std::fs::File::open(d.join("f")).unwrap();
        assert_eq!(check_stdin_pipe(&OwnedFd::from(f)).expect_err("a read-only file").code, code::BAD_ARGS);
    }

    /// Review A M3 / B3: no-lan denies the IPv6 encodings of private IPv4,
    /// the benchmark and IETF ranges, and this machine's own on-link
    /// prefixes and addresses (a dual-stack LAN's global IPv6).
    #[test]
    fn no_lan_denies_the_whole_lan() {
        for r in ["2002::/16", "64:ff9b::/96", "198.18.0.0/15", "192.0.0.0/24", "10.0.0.0/8", "fc00::/7"] {
            assert!(NO_LAN_DENY.contains(&r), "{r}");
        }
        use std::net::IpAddr;
        assert_eq!(prefix_of("192.168.7.42".parse::<IpAddr>().unwrap(), 24), "192.168.7.0/24");
        assert_eq!(prefix_of("2a01:4f8:1:2:3:4:5:6".parse::<IpAddr>().unwrap(), 64), "2a01:4f8:1:2::/64");
        assert_eq!(prefix_of("203.0.113.9".parse::<IpAddr>().unwrap(), 32), "203.0.113.9/32");
        let extra = lan_deny_extra();
        assert!(extra.iter().all(|p| !p.starts_with("127.") && !p.starts_with("::1/")), "loopback stays: {extra:?}");
        let mut p = plan();
        p.network = Network::NoLan;
        p.lan_extra = vec!["2a01:4f8:1:2::/64".into(), "2a01:4f8:1:2::9/128".into()];
        let a = systemd_run_argv(&p);
        let deny = a.iter().find(|x| x.starts_with("IPAddressDeny=")).unwrap();
        assert!(deny.contains("2002::/16") && deny.contains("2a01:4f8:1:2::/64") && deny.contains("2a01:4f8:1:2::9/128"), "{deny}");
    }

    #[test]
    fn template_walls_the_job() {
        let a = systemd_run_argv(&plan());
        let has = |s: &str| a.iter().any(|x| x == s);
        assert_eq!(a[0], "systemd-run");
        for s in [
            "--unit=k2job-j1-g1.service",
            "--uid=990",
            "--gid=991",
            "--pipe",
            "--wait",
            "RemainAfterExit=yes",
            "ProtectHome=yes",
            "ProtectSystem=strict",
            "NoNewPrivileges=yes",
            "BindPaths=/var/lib/k2node/jobs/j1-g1/tmp:/tmp /var/lib/k2node/jobs/j1-g1/var-tmp:/var/tmp",
            "UMask=0002",
            "ProtectClock=yes",
            "MemoryHigh=1932735283",
            "MemoryMax=2147483648",
            "MemorySwapMax=0",
            "CPUQuota=400%",
            "TimeoutStopSec=10",
            "ReadWritePaths=/var/lib/k2node/jobs/j1-g1 /var/lib/k2node/cache/pk/target-1",
            "InaccessiblePaths=-/var/lib/k2node/state -/etc/k2-node",
        ] {
            assert!(has(s), "{s} missing from {a:?}");
        }
        assert!(!has("PrivateTmp=yes"), "tmp is the job's own folders (review B F1)");
        assert!(!has("PrivateNetwork=yes"), "network = full");
        assert!(has("--slice=k2-jobs.slice"), "the owner keeps today's slice");
        assert!(has("TemporaryFileSystem=/dev/shm:mode=1777") && has("RemoveIPC=yes"), "own /dev/shm, IPC gone with the user");
        assert!(!a.iter().any(|x| x.starts_with("IPAddressDeny")), "network = on adds no address rule");
        assert!(!has("ProtectProc=invisible") && !has("PrivateIPC=yes"), "only when systemd has them");
        let tail = &a[a.len() - 4..];
        assert_eq!(tail, ["--", "/usr/local/libexec/k2-node", "job-exec", "/var/lib/k2node/jobs/j1-g1/exec/exec.json"], "root's binary runs root's shim; argv never on the command line");
        let mut p = plan();
        p.network = Network::None;
        p.mem_bytes = None;
        p.cpu_millis = Some(5);
        let a = systemd_run_argv(&p);
        assert!(a.iter().any(|x| x == "PrivateNetwork=yes") && a.iter().any(|x| x == "IPAddressDeny=any"));
        // 0.46.14: its own loopback works (the address filter covers lo too).
        assert!(a.iter().any(|x| x == "IPAddressAllow=localhost"), "{a:?}");
        assert!(!a.iter().any(|x| x.starts_with("NetworkNamespacePath")));
        assert!(a.iter().any(|x| x.contains("-/run/systemd/resolve")), "no DNS side channel");
        assert!(!a.iter().any(|x| x.starts_with("MemoryMax") || x.starts_with("MemoryHigh")), "no --mem: neither");
        assert!(a.iter().any(|x| x == "CPUQuota=1%"), "never below 1%");
    }

    /// 0.46.17 (on nodes running k2-node 0.46.14:
    /// a connect to 127.0.0.1 inside the job never completed). systemd's
    /// address filter covers `lo` too, and drops (never refuses) what it
    /// denies, so a unit with a deny and no loopback allow hangs every
    /// local client. Every unit shape with an address filter allows
    /// `localhost` (127.0.0.0/8 and ::1, which wins over a deny), even when
    /// this machine's own "LAN" prefix is wide enough to cover loopback.
    #[test]
    fn every_filtered_unit_allows_its_own_loopback() {
        let allows_lo = |a: &[String]| a.iter().any(|x| x == "IPAddressAllow=localhost");
        let mut shapes: Vec<(&str, UnitPlan)> = Vec::new();
        let mut none = plan();
        none.network = Network::None;
        shapes.push(("none", none.clone()));
        let mut dummies = none.clone();
        dummies.netns = Some(PathBuf::from("/run/netns/k2job-j1-g1"));
        dummies.allow_ips = vec!["10.254.254.1/32".into()];
        shapes.push(("none + dummies", dummies));
        let mut no_lan = plan();
        no_lan.network = Network::NoLan;
        shapes.push(("no-lan", no_lan.clone()));
        // An interface with a /0 (or a short mask) on node-a: its on-link
        // prefix covers 127.0.0.1 and ::1.
        let mut wide = no_lan.clone();
        wide.lan_extra = vec!["0.0.0.0/0".into(), "::/0".into(), "120.0.0.0/5".into()];
        shapes.push(("no-lan, a /0 on-link prefix", wide));
        let mut tenant = no_lan;
        tenant.unit = "k2job-t3-0123456789abcdef.service".into();
        tenant.slice = slice_name(3);
        tenant.restrict_userns = true;
        shapes.push(("a team tenant's no-lan", tenant));
        for (what, p) in &shapes {
            let a = systemd_run_argv(p);
            assert!(a.iter().any(|x| x.starts_with("IPAddressDeny=")), "{what}: {a:?}");
            assert!(allows_lo(&a), "{what}: a deny without IPAddressAllow=localhost drops loopback: {a:?}");
            assert_unit_props_parse(&a);
        }
        // `on` has no filter at all (loopback is the host's).
        let on = systemd_run_argv(&plan());
        assert!(!on.iter().any(|x| x.starts_with("IPAddressDeny=") || x.starts_with("IPAddressAllow=")), "{on:?}");
    }

    /// Every `-p` of a job unit is one systemd 255's `systemd-run` parses
    /// client side for a transient *service* (the unit type we use: never
    /// `--scope`, which takes no exec properties such as
    /// `NetworkNamespacePath=`), and no address rule mixes a keyword with
    /// prefixes. A failure here is a start that systemd-run refuses with
    /// exit 1 and no unit.
    fn assert_unit_props_parse(a: &[String]) {
        assert!(!a.iter().any(|x| x == "--scope" || x.starts_with("--scope=")), "a job unit is a service: {a:?}");
        assert!(a.iter().any(|x| x.starts_with("--unit=") && x.ends_with(".service")), "{a:?}");
        let props: Vec<&str> = a.windows(2).filter(|w| w[0] == "-p").map(|w| w[1].as_str()).collect();
        assert!(!props.is_empty(), "{a:?}");
        for p in &props {
            let (k, v) = p.split_once('=').unwrap_or_else(|| panic!("-p {p} has no '=': {a:?}"));
            assert!(!k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric()), "-p {p}: bad property name");
            if k == "IPAddressAllow" || k == "IPAddressDeny" {
                assert!(ip_access_value_ok(v), "systemd-run can't parse -p {p} (a keyword only as the whole value)");
            }
        }
        // One namespace per unit: root's, or a private one, never both.
        let netns = props.iter().filter(|p| p.starts_with("NetworkNamespacePath=")).count();
        let private = props.iter().filter(|p| **p == "PrivateNetwork=yes").count();
        assert!(netns + private <= 1, "{props:?}");
    }

    /// The parse rule itself, as systemd 255's systemd-run applies it
    /// (reproduced on Ubuntu 24.04, systemd 255.4-1ubuntu8.18, compute job
    /// 36994e26: `IPAddressAllow=localhost 10.254.254.1/32` → "Failed to
    /// parse IP address prefix: localhost", exit 1; the split form gets as
    /// far as the D-Bus call).
    #[test]
    fn ip_access_values_take_a_keyword_only_alone() {
        for ok in ["any", "localhost", "link-local", "multicast", "10.254.254.1/32", "10.254.254.1/32 fd00::1/128", "fd00::1", "0.0.0.0/8 2002::/16"] {
            assert!(ip_access_value_ok(ok), "{ok}");
        }
        for bad in ["", " ", "localhost 10.254.254.1/32", "10.254.254.1/32 localhost", "any ::1/128", "10.0.0.1/33", "fd00::1/129", "example.com", "10.0.0.1/x"] {
            assert!(!ip_access_value_ok(bad), "{bad:?}");
        }
    }

    /// Every network shape's unit parses: on, no-lan (with this machine's
    /// extra prefixes), none, none with dummies, a team tenant's, a GPU-less
    /// owner's.
    #[test]
    fn every_job_unit_shape_is_one_systemd_run_parses() {
        for network in [Network::On, Network::NoLan, Network::None] {
            for dummies in [false, true] {
                let mut p = plan();
                p.network = network;
                p.lan_extra = vec!["192.168.7.0/24".into(), "2a01:4f8:1:2::/64".into()];
                p.restrict_userns = true;
                if dummies && network == Network::None {
                    p.netns = Some(crate::admin::netns::netns_path("k2job-j1-g1"));
                    p.allow_ips = vec!["10.254.254.1/32".into(), "fd00:6b32::7/128".into()];
                }
                assert_unit_props_parse(&systemd_run_argv(&p));
            }
        }
    }

    /// 0.46.14 (`--netns-dummy`): a unit with its own namespace joins root's
    /// (`NetworkNamespacePath=`, never `PrivateNetwork` beside it), keeps
    /// the address filter, and lets through only loopback and its dummy
    /// interfaces' prefixes.
    #[test]
    fn a_unit_with_dummies_joins_roots_namespace_and_allows_only_them() {
        let mut p = plan();
        p.network = Network::None;
        p.netns = Some(crate::admin::netns::netns_path("k2job-j1-g1"));
        p.allow_ips = vec!["10.254.254.1/32".into(), "fd00::1/128".into()];
        let a = systemd_run_argv(&p);
        let has = |s: &str| a.iter().any(|x| x == s);
        assert!(has("NetworkNamespacePath=/run/netns/k2job-j1-g1"), "{a:?}");
        assert!(!has("PrivateNetwork=yes"), "one namespace: root's");
        assert!(has("IPAddressDeny=any"));
        // Two assignments (systemd merges them): the keyword alone, then the
        // prefixes. Never `localhost 10.254.254.1/32` in one: systemd-run
        // can't parse that and exits 1 before the unit exists (on a compute node).
        assert!(has("IPAddressAllow=localhost"), "{a:?}");
        assert!(has("IPAddressAllow=10.254.254.1/32 fd00::1/128"), "{a:?}");
        assert_eq!(a.iter().filter(|x| x.starts_with("IPAddressAllow=")).count(), 2, "{a:?}");
        assert_unit_props_parse(&a);
        assert!(
            a.iter().any(|x| x.contains("-/run/systemd/resolve")),
            "no DNS side channel"
        );
        // The namespace is only ever for `none`: on/no-lan never get one, nor
        // the dummies' prefixes. No-lan's only allow is its loopback (0.46.17).
        p.network = Network::NoLan;
        let a = systemd_run_argv(&p);
        assert!(!a.iter().any(|x| x.starts_with("NetworkNamespacePath")), "{a:?}");
        let allows: Vec<&String> = a.iter().filter(|x| x.starts_with("IPAddressAllow")).collect();
        assert_eq!(allows, vec!["IPAddressAllow=localhost"], "{a:?}");
        // The wire: a start carries its dummies; an older executor's
        // Started names no namespace (the node then stops the unit).
        let s = JobStart {
            key: "j1-g1".into(),
            root: "/r".into(),
            rw: vec![],
            network_none: true,
            mem_bytes: None,
            cpu_millis: None,
            stop_grace_secs: 1,
            tenant: 0,
            no_lan: false,
            stdin: false,
            max_secs: None,
            job_uid: false,
            gpu: None,
            cpu_weight: None,
            netns_dummies: vec![k2_node_proto::jobnet::Dummy {
                name: "sewlane0".into(),
                addr: "10.254.254.1/32".into(),
            }],
            userns: false,
            no_addr_filter: false,
            fixed_src_mount: false,
        };
        let text = serde_json::to_string(&JobOp::Start(s.clone())).unwrap();
        assert!(
            text.contains(r#""netns_dummies":[{"name":"sewlane0","addr":"10.254.254.1/32"}]"#),
            "{text}"
        );
        assert_eq!(
            serde_json::from_str::<JobOp>(&text).unwrap(),
            JobOp::Start(s)
        );
        let old: JobAnswer =
            serde_json::from_str(r#"{"answer":"started","unit":"k2job-j1-g1.service"}"#).unwrap();
        assert!(matches!(old, JobAnswer::Started { netns: None, .. }));
        let new = JobAnswer::Started {
            unit: "k2job-j1-g1.service".into(),
            uid_index: None,
            gpu: None,
            netns: Some("k2job-j1-g1".into()),
        };
        assert_eq!(
            serde_json::from_str::<JobAnswer>(&serde_json::to_string(&new).unwrap()).unwrap(),
            new
        );
        let ready: JobAnswer =
            serde_json::from_str(r#"{"answer":"ready","job_user":"k2job","netns":true}"#).unwrap();
        assert!(matches!(ready, JobAnswer::Ready { netns: true, .. }));
    }

    /// A tenant's unit (S3a): its own uid/gid and slice, other users'
    /// processes invisible, its own IPC, and `no-lan` closing every
    /// private, link-local, tailnet/CGNAT and multicast range (V62).
    #[test]
    fn a_tenant_unit_is_walled_from_the_lan_and_other_users() {
        let mut p = plan();
        p.unit = "k2job-t3-0123456789abcdef.service".into();
        p.job_uid = 61003;
        p.group_gid = 61003;
        p.slice = slice_name(3);
        p.protect_proc = true;
        p.private_ipc = true;
        p.network = Network::NoLan;
        let a = systemd_run_argv(&p);
        let has = |s: &str| a.iter().any(|x| x == s);
        for s in ["--uid=61003", "--gid=61003", "--slice=k2-jobs-t3.slice", "ProtectProc=invisible", "PrivateIPC=yes"] {
            assert!(has(s), "{s} missing from {a:?}");
        }
        assert!(!a.iter().any(|x| x.starts_with("ProcSubset")), "V75: /proc/meminfo stays readable");
        let deny = a.iter().find(|x| x.starts_with("IPAddressDeny=")).expect("no-lan denies addresses");
        for r in ["10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "169.254.0.0/16", "100.64.0.0/10", "0.0.0.0/8", "224.0.0.0/4", "fc00::/7", "fe80::/10", "ff00::/8"] {
            assert!(deny.split([' ', '=']).any(|x| x == r), "{r} missing from {deny}");
        }
        assert!(!deny.contains("127.") && !deny.contains("::1"), "loopback stays: {deny}");
        assert!(!has("PrivateNetwork=yes"), "no-lan keeps the internet");
    }

    /// V48: the slot is in the key, and an owner key can never read as a
    /// tenant's (it always ends `-g<digits>`; `g` isn't hex).
    #[test]
    fn keys_and_units_carry_their_slot() {
        for slot in 1..8u8 {
            let k = crate::node::job_key(slot, "j", 1);
            assert_eq!(key_slot(&k), slot, "{k}");
            assert_eq!(unit_slot(&unit_name(&k).unwrap()), Some(slot));
        }
        for owner in ["j-g1", "t1-0123456789abcdef-g1", "t1-0123456789ABCDEF", "t0-0123456789abcdef", "t8-0123456789abcdef", "t1-0123456789abcde", "t1_0123456789abcdef"] {
            assert_eq!(key_slot(owner), 0, "{owner}");
        }
        assert_eq!(unit_slot("sshd.service"), None);
        assert_eq!((tenant_user_name(2), tenant_group_name(2), slice_name(2)), ("k2job-2".into(), "k2t-2".into(), "k2-jobs-t2.slice".into()));
    }

    #[test]
    fn show_parsing_and_endings() {
        let running = parse_show("LoadState=loaded\nActiveState=active\nSubState=running\nResult=success\nExecMainCode=0\nExecMainStatus=0\n");
        assert!(running.loaded && !running.ended() && running.exit().is_none());
        let done = parse_show("LoadState=loaded\nActiveState=active\nSubState=exited\nResult=success\nExecMainCode=1\nExecMainStatus=0\n");
        assert!(done.ended());
        assert_eq!(done.exit(), Some((Some(0), None)));
        let failed = parse_show("LoadState=loaded\nActiveState=failed\nSubState=failed\nResult=exit-code\nExecMainCode=1\nExecMainStatus=3\n");
        assert_eq!(failed.exit(), Some((Some(3), None)));
        let oom = parse_show("LoadState=loaded\nActiveState=failed\nSubState=failed\nResult=oom-kill\nExecMainCode=2\nExecMainStatus=9\n");
        assert!(oom.ended() && oom.oom());
        assert_eq!(oom.exit(), Some((None, Some(9))));
        // A started unit systemd no longer knows was stopped and collected
        // (found on Ubuntu 24.04, systemd 255): ended, with no exit to tell
        // and never a made-up "success" exit code.
        let gone = parse_show("LoadState=not-found\nActiveState=inactive\nSubState=dead\nResult=success\nExecMainCode=0\nExecMainStatus=0\n");
        assert!(gone.ended());
        assert_eq!(gone.exit(), None);
        assert!(!gone.oom());
        assert_eq!(parse_oom_kills("low 0\nhigh 0\nmax 12\noom 1\noom_kill 2\noom_group_kill 0\n"), 2);
        assert_eq!(parse_oom_kills(""), 0);
        assert_eq!(systemd_version("systemd 255 (255.4-1ubuntu8.18)\n+PAM +AUDIT"), Some(255));
        assert_eq!(systemd_version("systemd 257.2-3-arch (257.2-3-arch)"), Some(257));
        assert_eq!(systemd_version("nonsense"), None);
    }

    #[test]
    fn unit_names_are_plain() {
        assert_eq!(unit_name("abc-g1").as_deref(), Some("k2job-abc-g1.service"));
        for bad in ["", "a/b", "a b", "../x", "a.service", "a;b"] {
            assert!(unit_name(bad).is_none(), "{bad}");
        }
        assert!(valid_unit("k2job-abc-g1.service"));
        for bad in ["sshd.service", "k2job-.service", "k2job-a/b.service", "k2-node.service", "k2job-a.socket"] {
            assert!(!valid_unit(bad), "{bad}");
        }
    }

    #[test]
    fn paths_are_confined_after_resolving_links() {
        let home = crate::util::temp_dir("jobpaths").join("home");
        for d in ["jobs/j1-g1/src", "cache/pk/target-1", "state", "etc"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let home = std::fs::canonicalize(&home).unwrap();
        let (r, rw) = check_paths(&home, 0, &home.join("jobs/j1-g1"), &[home.join("jobs/j1-g1/src"), home.join("cache/pk/target-1")]).unwrap();
        assert_eq!(r, home.join("jobs/j1-g1"));
        assert_eq!(rw.len(), 2);
        // A symlink in a node-writable dir can't widen the job.
        std::os::unix::fs::symlink(home.join("state"), home.join("cache/pk/sneaky")).unwrap();
        std::os::unix::fs::symlink(home.join("etc"), home.join("jobs/j1-g1/out")).unwrap();
        for bad in [home.join("cache/pk/sneaky"), home.join("jobs/j1-g1/out"), home.join("state"), home.join("cache"), PathBuf::from("/etc")] {
            assert!(check_paths(&home, 0, &home.join("jobs/j1-g1"), std::slice::from_ref(&bad)).is_err(), "{}", bad.display());
        }
        assert!(check_paths(&home, 0, &home.join("jobs"), &[]).is_err(), "jobs/ itself isn't a job root");
        assert!(check_paths(&home, 0, &home.join("jobs/j1-g1/src"), &[]).is_err(), "one level under jobs/");
        assert!(check_paths(&home, 0, &home.join("state"), &[]).is_err());
        assert_eq!(check_reclaim(&home, &home.join("jobs/j1-g1"), 0).unwrap(), home.join("jobs/j1-g1"));
        assert_eq!(check_reclaim(&home, &home.join("cache/pk/target-1"), 0).unwrap(), home.join("cache/pk/target-1"));
        for bad in [home.join("jobs"), home.join("cache"), home.join("state"), home.join("cache/pk/sneaky"), home.join("jobs/j1-g1/out"), home.join("jobs/j1-g1/../j1-g1")] {
            assert!(check_reclaim(&home, &bad, 0).is_err(), "{}", bad.display());
        }
    }

    /// V54: a tenant's job root is under `<home>-t/<slot>/jobs/`, and
    /// never under the owner's or another tenant's; the root itself must
    /// be the real folder (a link planted in its place is refused).
    #[test]
    fn tenant_paths_are_confined_to_the_tenant_root() {
        let base = std::fs::canonicalize(crate::util::temp_dir("tenantpaths")).unwrap();
        let home = base.join("home");
        let l = crate::paths::Layout::new(&home, "/nonexistent");
        for d in [home.join("jobs/o-g1"), home.join("cache/pk")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for slot in [1u8, 2] {
            let t = l.tenant(slot);
            for d in [t.jobs().join("k"), t.cache().join("pk/target-1"), t.tmp()] {
                std::fs::create_dir_all(d).unwrap();
            }
        }
        let t1 = l.tenant(1);
        let (r, rw) = check_paths(&home, 1, &t1.jobs().join("k"), &[t1.cache().join("pk/target-1"), t1.tmp()]).unwrap();
        assert_eq!((r, rw.len()), (t1.jobs().join("k"), 2));
        let t2 = l.tenant(2);
        for (root, rw) in [
            (t2.jobs().join("k"), vec![]),
            (home.join("jobs/o-g1"), vec![]),
            (t1.jobs().join("k"), vec![t2.cache().join("pk/target-1")]),
            (t1.jobs().join("k"), vec![home.join("cache/pk")]),
            (t1.jobs().join("k"), vec![t2.tmp()]),
            (t1.jobs().join("k"), vec![t1.cache()]),
        ] {
            assert!(check_paths(&home, 1, &root, &rw).is_err(), "{} {rw:?}", root.display());
        }
        assert!(check_paths(&home, 0, &t1.jobs().join("k"), &[]).is_err(), "the owner's job never runs in a tenant root");
        assert_eq!(check_reclaim(&home, &t1.jobs().join("k"), 1).unwrap(), t1.jobs().join("k"));
        assert_eq!(check_reclaim(&home, &t2.cache().join("pk/target-1"), 2).unwrap(), t2.cache().join("pk/target-1"));
        assert!(check_reclaim(&home, &t1.root(), 1).is_err() && check_reclaim(&home, &t1.repos(), 1).is_err());
        // Only the slot the caller names (review A-disk 1).
        assert!(check_reclaim(&home, &t2.cache().join("pk/target-1"), 1).is_err(), "slot 2's cache isn't slot 1's");
        assert!(check_reclaim(&home, &home.join("jobs/o-g1"), 1).is_err(), "nor the owner's");
        assert!(check_reclaim(&home, &t1.jobs().join("k"), 0).is_err(), "the owner's reclaim stays in its own home");
        // Slot 3's root is a link to slot 1's: refused.
        std::os::unix::fs::symlink(t1.root(), l.tenant(3).root()).unwrap();
        assert!(check_paths(&home, 3, &l.tenant(3).jobs().join("k"), &[]).is_err());
        assert!(slot_roots(&home, 3).is_err() && slot_roots(&home, 8).is_err());
    }

    /// Review A-disk 1: a link a job planted in its own job dir or cache,
    /// pointing at another server's live job dir, is refused (root would
    /// re-own what it points at), wherever on the path it sits.
    #[test]
    fn a_planted_link_to_another_servers_tree_is_refused() {
        let base = std::fs::canonicalize(crate::util::temp_dir("reclaimlink")).unwrap();
        let home = base.join("home");
        let l = crate::paths::Layout::new(&home, "/nonexistent");
        std::fs::create_dir_all(home.join("jobs")).unwrap();
        std::fs::create_dir_all(home.join("cache")).unwrap();
        for slot in [1u8, 2] {
            let t = l.tenant(slot);
            for d in [t.jobs().join("k-g1/home"), t.cache().join("pk/target-1"), t.tmp()] {
                std::fs::create_dir_all(d).unwrap();
            }
        }
        let (t1, t2) = (l.tenant(1), l.tenant(2));
        std::fs::write(t2.jobs().join("k-g1/home/secret"), "b").unwrap();
        std::os::unix::fs::symlink(t2.jobs().join("k-g1"), t1.jobs().join("k-g1/target")).unwrap();
        std::os::unix::fs::symlink(t2.cache().join("pk"), t1.cache().join("pk2")).unwrap();
        std::os::unix::fs::symlink(t2.jobs().join("k-g1"), t1.jobs().join("evil-g1")).unwrap();
        for bad in [t1.jobs().join("k-g1/target"), t1.jobs().join("k-g1/target/home"), t1.cache().join("pk2/target-1"), t1.jobs().join("evil-g1")] {
            let e = check_reclaim(&home, &bad, 1).unwrap_err();
            assert!(e.message.contains("no link"), "{}: {e:?}", bad.display());
            // Through root's whole path, too: nothing is chowned (the
            // walk is never reached; uid/gid are this user's own here).
            let me = unsafe { (libc::geteuid(), libc::getegid()) };
            assert!(reclaim_checked(&home, &bad, 1, me.0, me.1).is_err(), "{}", bad.display());
        }
        // The real trees stay reclaimable by their own slot.
        assert!(check_reclaim(&home, &t1.jobs().join("k-g1/home"), 1).is_ok());
        assert!(check_reclaim(&home, &t2.jobs().join("k-g1"), 2).is_ok());
    }

    /// Review C L1: what root binds over a job's /tmp and /var/tmp must be
    /// the job root's own plain folders, made by the node: a planted link
    /// (to another tenant's tree, or anywhere) or a file is refused.
    #[test]
    fn the_tmp_bind_sources_are_plain_folders_of_the_node() {
        use std::os::unix::fs::MetadataExt;
        let base = std::fs::canonicalize(crate::util::temp_dir("bindsrc")).unwrap();
        let me = std::fs::metadata(&base).unwrap().uid();
        let ok = base.join("ok-g1");
        let elsewhere = base.join("elsewhere");
        for d in [ok.join("tmp"), ok.join("var-tmp"), elsewhere.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        check_bind_sources(&ok, me, false).unwrap();
        let linked = base.join("linked-g1");
        std::fs::create_dir_all(linked.join("tmp")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, linked.join("var-tmp")).unwrap();
        let e = check_bind_sources(&linked, me, false).unwrap_err();
        assert!(e.message.contains("not a link"), "{e:?}");
        let file = base.join("file-g1");
        std::fs::create_dir_all(file.join("var-tmp")).unwrap();
        std::fs::write(file.join("tmp"), "x").unwrap();
        assert!(check_bind_sources(&file, me, false).is_err(), "a file isn't a folder");
        let missing = base.join("missing-g1");
        std::fs::create_dir_all(missing.join("tmp")).unwrap();
        assert!(check_bind_sources(&missing, me, false).is_err(), "a missing folder fails the start");
        if me != 0 {
            assert!(check_bind_sources(&ok, me + 1, false).is_err(), "another user's folders are refused");
        }
        // 0.47.6, the fixed checkout mount: `src` is checked too, only then.
        assert!(check_bind_sources(&ok, me, true).is_err(), "no src: refused with the mount");
        std::fs::create_dir_all(ok.join("src")).unwrap();
        check_bind_sources(&ok, me, true).unwrap();
        let planted = base.join("planted-g1");
        for d in ["tmp", "var-tmp"] {
            std::fs::create_dir_all(planted.join(d)).unwrap();
        }
        std::os::unix::fs::symlink("/etc", planted.join("src")).unwrap();
        check_bind_sources(&planted, me, false).unwrap();
        let e = check_bind_sources(&planted, me, true).unwrap_err();
        assert_eq!(e.code, code::BAD_ARGS);
        assert!(e.message.contains("src must be a plain folder (not a link)"), "a link at src would bind /etc at /work/src: {e:?}");
        let filed = base.join("filed-g1");
        for d in ["tmp", "var-tmp"] {
            std::fs::create_dir_all(filed.join(d)).unwrap();
        }
        std::fs::write(filed.join("src"), "x").unwrap();
        assert!(check_bind_sources(&filed, me, true).is_err(), "a file at src isn't a folder");
        if me != 0 {
            assert!(check_bind_sources(&ok, me + 1, true).is_err(), "another user's src is refused");
        }
    }

    /// Review A-disk 1, as root (Linux container / CI root runs): a link
    /// planted in slot 1's job dir pointing at slot 2's job dir is
    /// refused, and slot 2's files keep their owner.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "root only: chowns"]
    fn as_root_a_planted_link_leaves_the_other_servers_owner_alone() {
        use std::os::unix::fs::chown;
        assert_eq!(unsafe { libc::geteuid() }, 0, "run as root (--include-ignored in the root container)");
        use std::os::unix::fs::MetadataExt;
        let base = std::fs::canonicalize(crate::util::temp_dir("reclaimroot")).unwrap();
        let home = base.join("home");
        let l = crate::paths::Layout::new(&home, "/nonexistent");
        std::fs::create_dir_all(home.join("jobs")).unwrap();
        std::fs::create_dir_all(home.join("cache")).unwrap();
        for slot in [1u8, 2] {
            let t = l.tenant(slot);
            for d in [t.jobs().join("k-g1/home"), t.cache(), t.tmp()] {
                std::fs::create_dir_all(d).unwrap();
            }
        }
        let (t1, t2) = (l.tenant(1), l.tenant(2));
        let secret = t2.jobs().join("k-g1/home/secret");
        std::fs::write(&secret, "b").unwrap();
        chown(&secret, Some(4242), Some(4242)).unwrap();
        chown(t2.jobs().join("k-g1/home"), Some(4242), Some(4242)).unwrap();
        std::os::unix::fs::symlink(t2.jobs().join("k-g1"), t1.jobs().join("k-g1/target")).unwrap();
        assert!(reclaim_checked(&home, &t1.jobs().join("k-g1/target"), 1, 4343, 4343).is_err());
        assert!(reclaim_checked(&home, &t2.jobs().join("k-g1"), 1, 4343, 4343).is_err(), "named slot 1, slot 2's tree");
        assert_eq!(std::fs::metadata(&secret).unwrap().uid(), 4242, "slot 2's file keeps its owner");
        // Control: slot 1's own tree is reclaimed (the link itself, not
        // what it points at).
        chown(t1.jobs().join("k-g1/home"), Some(4242), Some(4242)).unwrap();
        reclaim_checked(&home, &t1.jobs().join("k-g1"), 1, 4343, 4343).unwrap();
        assert_eq!(std::fs::metadata(t1.jobs().join("k-g1/home")).unwrap().uid(), 4343);
        assert_eq!(std::fs::metadata(&secret).unwrap().uid(), 4242, "still: the walk never follows the link");
    }

    #[test]
    fn job_user_is_never_root_or_the_node_user() {
        assert!(check_job_user("root", "k2node").is_err());
        assert!(check_job_user("no-such-user-k2x", "k2node").is_err());
        assert!(check_job_user("a b", "k2node").is_err());
        let me = crate::node::current_user();
        assert!(check_job_user(&me, &me).is_err(), "the node user can't be the job user");
    }

    #[test]
    fn jobs_file_round_trip_and_strict() {
        let d = crate::util::temp_dir("jobsfile");
        assert_eq!(read_jobs_file(&d).unwrap(), None);
        std::fs::write(d.join(JOBS_FILE), "job_user = \"k2job\"\n").unwrap();
        assert_eq!(read_jobs_file(&d).unwrap(), Some(JobsFile { job_user: "k2job".into(), tenants: Default::default(), microvm: None }));
        std::fs::write(d.join(JOBS_FILE), "job_user = \"k2job\"\nextra = 1\n").unwrap();
        assert!(read_jobs_file(&d).is_err(), "fail closed");
        // Tenant users by slot; the owner (slot 0) is always `job_user`.
        std::fs::write(
            d.join(JOBS_FILE),
            "job_user = \"k2job\"\n\n[tenants]\n1 = { user = \"k2job-1\", uid = 61001, gid = 61001 }\n",
        )
        .unwrap();
        let f = read_jobs_file(&d).unwrap().unwrap();
        assert_eq!(f.tenant(1), Some(&TenantUser { user: "k2job-1".into(), uid: 61001, gid: 61001 }));
        assert_eq!((f.tenant(0), f.tenant(2)), (None, None));
        let back: JobsFile = toml::from_str(&toml::to_string(&f).unwrap()).unwrap();
        assert_eq!(back, f);
        std::fs::write(d.join(JOBS_FILE), "job_user = \"k2job\"\n[tenants]\n1 = { user = \"k2job-1\", uid = 1, gid = 1, shell = \"x\" }\n").unwrap();
        assert!(read_jobs_file(&d).is_err(), "tenant lines are strict too");
    }

    #[test]
    fn ops_round_trip_on_the_wire() {
        let ops = [
            JobOp::Ready,
            JobOp::Start(JobStart { key: "j-g1".into(), root: "/r".into(), rw: vec![], network_none: true, mem_bytes: Some(1), cpu_millis: None, stop_grace_secs: 10, tenant: 2, no_lan: true, stdin: false, max_secs: Some(60), job_uid: false, gpu: None, cpu_weight: None, netns_dummies: vec![], userns: false, no_addr_filter: false, fixed_src_mount: false }),
            JobOp::Start(JobStart { key: "j-g2".into(), root: "/r".into(), rw: vec![], network_none: false, mem_bytes: Some(1), cpu_millis: None, stop_grace_secs: 10, tenant: 0, no_lan: false, stdin: true, max_secs: None, job_uid: true, gpu: None, cpu_weight: None, netns_dummies: vec![], userns: false, no_addr_filter: false, fixed_src_mount: false }),
            JobOp::Start(JobStart { key: "j-g3".into(), root: "/r".into(), rw: vec![], network_none: false, mem_bytes: Some(1), cpu_millis: None, stop_grace_secs: 10, tenant: 1, no_lan: false, stdin: false, max_secs: None, job_uid: false, gpu: Some(k2_node_proto::gpu::GpuAsk::one(k2_node_proto::gpu::GpuVendor::Amd)), cpu_weight: None, netns_dummies: vec![], userns: false, no_addr_filter: false, fixed_src_mount: false }),
            JobOp::KeyTaint { node_fp: "a".repeat(64), mark: Some("--dev".into()) },
            JobOp::KeyTaint { node_fp: "a".repeat(64), mark: None },
            JobOp::Tenants,
            JobOp::TenantPrepare(share::TenantPrepare { slot: 1, trust: share::Trust::Own, weight: 1, network: Network::On }),
            JobOp::TenantWipe(share::TenantWipe { slot: 1 }),
            JobOp::Status { unit: "k2job-j-g1.service".into() },
            JobOp::Reclaim { path: "/r".into(), slot: 2 },
            JobOp::GpuUsage { unit: "k2job-j-g1.service".into() },
            JobOp::VmStatus { key: "ab".repeat(16) + "-g1" },
            JobOp::VmStop {
                key: "ab".repeat(16) + "-g1",
                account: "acct-42".into(),
                ws_key: "0123456789abcdef".into(),
            },
            JobOp::VmRelease {
                key: "ab".repeat(16) + "-g1",
                account: "acct-42".into(),
                ws_key: "0123456789abcdef".into(),
            },
            JobOp::VmStart(super::super::vmops::VmStartOp {
                start: super::super::vm::VmStart {
                    key: "ab".repeat(16) + "-g1",
                    size: super::super::vm::VmSize::S,
                    image: "2026.12.03-1".into(),
                    network: super::super::vm::VmNetwork::None,
                    account: "acct-42".into(),
                    ws_key: "0123456789abcdef".into(),
                    caches: vec!["cargo".into()],
                    max_secs: 600,
                    secrets: false,
                },
                grant: super::super::vmgrant::JobGrant {
                    key: "ab".repeat(16) + "-g1",
                    host: "pool-host-1".into(),
                    account: "acct-42".into(),
                    ws_key: "0123456789abcdef".into(),
                    caches: vec!["cargo".into()],
                    size: super::super::vm::VmSize::S,
                    image: "2026.12.03-1".into(),
                    network: super::super::vm::VmNetwork::None,
                    max_secs: 600,
                    issued_at: 1,
                    expires_at: 2,
                    kid: "g1".into(),
                    sig: "c2ln".into(),
                },
            }),
        ];
        for op in ops {
            let s = serde_json::to_string(&op).unwrap();
            assert_eq!(serde_json::from_str::<JobOp>(&s).unwrap(), op);
        }
        // A 0.46.2 node's reclaim (no slot) is the owner's.
        assert_eq!(serde_json::from_str::<JobOp>(r#"{"do":"reclaim","path":"/r"}"#).unwrap(), JobOp::Reclaim { path: "/r".into(), slot: OWNER_SLOT });
        // A 0.46.2 node's start (no tenant, no no_lan) is the owner's.
        let old: JobOp = serde_json::from_str(r#"{"do":"start","key":"j-g1","root":"/r","rw":[],"network_none":false,"mem_bytes":null,"cpu_millis":null,"stop_grace_secs":10}"#).unwrap();
        let JobOp::Start(s) = old else { panic!() };
        assert_eq!((s.tenant, s.no_lan, s.stdin), (0, false, false));
        // A start without stdin is the 0.46.3 wire, byte for byte.
        let plain = JobOp::Start(JobStart { key: "k".into(), root: "/r".into(), rw: vec![], network_none: false, mem_bytes: None, cpu_millis: None, stop_grace_secs: 1, tenant: 0, no_lan: false, stdin: false, max_secs: None, job_uid: false, gpu: None, cpu_weight: None, netns_dummies: vec![], userns: false, no_addr_filter: false, fixed_src_mount: false });
        let text = serde_json::to_string(&plain).unwrap();
        assert!(!text.contains("stdin") && !text.contains("job_uid") && !text.contains("gpu") && !text.contains("netns"), "{text}");
        // An older executor's Ready (no stdin) reads as "can't relay stdin",
        // and as "no per-job uids" (C2).
        let a: JobAnswer = serde_json::from_str(r#"{"answer":"ready","job_user":"k2job"}"#).unwrap();
        assert_eq!(a, JobAnswer::Ready { job_user: "k2job".into(), stdin: false, job_uid: false, gpus: vec![], gpu_usage: false, gens_wall: false, cpu_weight: false, netns: false, userns: false, fixed_src_mount: false, microvm: None });
        // GPU jobs S6: a newer executor says it reads a job's GPU memory; a
        // Ready without it is 0.46.10's bytes.
        let r = JobAnswer::Ready { job_user: "k2job".into(), stdin: true, job_uid: false, gpus: vec![], gpu_usage: false, gens_wall: false, cpu_weight: false, netns: false, userns: false, fixed_src_mount: false, microvm: None };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"answer":"ready","job_user":"k2job","stdin":true}"#);
        let r = JobAnswer::Ready { job_user: "k2job".into(), stdin: true, job_uid: false, gpus: vec![], gpu_usage: true, gens_wall: false, cpu_weight: false, netns: false, userns: false, fixed_src_mount: false, microvm: None };
        let back: JobAnswer = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(back, r);
        let u = JobAnswer::GpuUsage(k2_node_proto::gpu::GpuMemUsage { bytes: 3 << 30, gtt_bytes: 3 << 30, clients: 1, pids: 2, ..Default::default() });
        assert_eq!(serde_json::from_str::<JobAnswer>(&serde_json::to_string(&u).unwrap()).unwrap(), u);
        // An older executor doesn't know the op: it never parses (so it
        // refuses), which is why the node asks only after Ready said so.
        assert!(serde_json::from_str::<JobOp>(r#"{"do":"gpu_usage","unit":"k2job-j-g1.service"}"#).is_ok());
        // An older executor's Started has no uid index: the node fails a
        // job_uid start on it.
        let a: JobAnswer = serde_json::from_str(r#"{"answer":"started","unit":"k2job-k.service"}"#).unwrap();
        assert_eq!(a, JobAnswer::Started { unit: "k2job-k.service".into(), uid_index: None, gpu: None, netns: None });
        let s = serde_json::to_string(&JobAnswer::Started { unit: "u".into(), uid_index: None, gpu: None, netns: None }).unwrap();
        assert_eq!(s, r#"{"answer":"started","unit":"u"}"#, "0.46.9's bytes");
        assert_eq!(serde_json::to_string(&JobAnswer::KeyTaint { tainted: true }).unwrap(), r#"{"answer":"key_taint","tainted":true}"#);
    }
}
