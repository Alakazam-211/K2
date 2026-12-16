//! The node core: local state, offers, assigns, and running jobs.
//!
//! One [`Node`] lives for the whole process. Sessions come and go
//! ([`crate::session`]); jobs keep running and journaling while no
//! session exists (no lease kill: these are the owner's own machines and
//! the controller is often a laptop, §11.5).
//!
//! Each connected server is a [`Tenant`] (prd-compute-shared-queue-v1):
//! its pin, ledger, session and paths. Solo mode, today's behaviour, is
//! one tenant: the owner at slot 0. The files of this module are owned by
//! one build lane each (§15.2):
//!
//! - `mod.rs`: the node-wide core (options, wall, local state, caps,
//!   status, keep-awake, housekeeping, the tenant registry);
//! - [`tenant`]: the per-server handle, its hub and paths;
//! - `offer.rs`: the per-session offer;
//! - `assign.rs`: `assign`, `cancel` and their state frames;
//! - `run.rs`: one job's life (toolchains, spawn behind the wall, wait,
//!   artifacts, finish);
//! - `sync_src.rs`: the job's code (mirror, fetch, bundle, dirty) and blob
//!   transfers;
//! - [`job_cache`]: `--cache NAME` folders that outlive a job (protocol 6).
//! - [`git_access`]: git tokens for a job's granted repos (protocol 8).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use k2_node_proto::crypto::SigningKey;
use k2_node_proto::frames::{Control, JobState, NodeLimits, PROTOCOL};
use k2_node_proto::refusal;
use k2_node_proto::results;
use k2_node_proto::share::{Slot, OWNER_SLOT};
use tokio::sync::watch;

use crate::cgroup::Cgroups;
use crate::config::{self, AvailabilityMode, ControlState, MachineFacts, OnOwnerReturn, Policy};
use crate::ledger::Clock;
use crate::locks::{self, LockScan, SmokeLock};
use crate::paths::Layout;
use crate::runner::{self, RssSampler};
use crate::slots::Slots;
use crate::status::Status;
use crate::sync::Git;
use crate::wall::Wall;

pub mod adopt;
mod assign;
pub mod cpu;
pub mod ci;
mod disk;
/// `--cold-slot` end to end (protocol 12; `disk`'s `clean_leased_slot`).
#[cfg(test)]
mod cold_slot_tests;
// The held foreign lock rides the offer apart from its refusal (prd-compute-care-0476 6a).
#[cfg(test)]
mod offer_lock_tests;
/// The cold retry after an inherited `disk_budget` stop (0.47.5).
#[cfg(test)]
mod cold_retry_tests;
pub mod egress_run;
pub mod gens_run;
pub mod git_access;
mod gpu;
pub mod job_cache;
pub mod lane_secrets;
mod offer;
pub mod owner_swap;
pub mod pkgreq;
pub mod provenance;
pub mod project_cache;
#[cfg(test)]
mod project_cache_tests;
pub mod roster;
mod run;
mod sim_glue;
pub mod stall_alert;
pub mod vmexec;
pub mod vmguest;
pub mod vmrun;
mod sync_src;
pub mod tenant;
pub mod warm;

pub use run::mem_cap_detail;
pub use run::disk_usage;
pub use tenant::{job_key, kind_name, Hub, Tenant, TransferEvent, TransferKey};

/// The product version (build.rs reads the daemon's), not the crate's.
pub const NODE_VERSION: &str = crate::PRODUCT_VERSION;

/// Knobs (tests shorten the waits).
#[derive(Clone)]
pub struct NodeOptions {
    pub layout: Layout,
    pub dev: bool,
    pub user: String,
    pub cancel_grace: Duration,
    pub config_poll: Duration,
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    pub offer_every: Duration,
    pub ping_every: Duration,
    pub transfer_timeout: Duration,
    pub keep_awake: bool,
    pub use_cgroups: bool,
    pub rss: Arc<dyn RssSampler>,
    pub rss_every: Duration,
    /// GPU jobs S2: how long `--exclusive --gpu` waits for a quiet host,
    /// and how often it looks (tests shorten both).
    pub quiet_wait: Duration,
    pub quiet_poll: Duration,
    pub clock: Arc<dyn Clock>,
    /// Override machine facts (tests).
    pub facts: Option<MachineFacts>,
    /// The root executor's socket (node admin).
    pub admin_socket: PathBuf,
    /// Send health facts (node admin §10). Off in tests.
    pub health: bool,
    /// The job wall to use; `None` = detect at start ([`detect_wall`]).
    pub wall: Option<Wall>,
    /// How often a job unit's state is read (Linux wall).
    pub unit_poll: Duration,
    /// How often the disk guard looks at free disk (module `disk`).
    pub disk_poll: Duration,
    /// Free bytes on the node's disk (tests fake it); `None` = statvfs.
    pub disk_free: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    /// The most entries a walk of a warm slot counts (2 million; tests
    /// shrink it). Past it the slot counts as over the warm cap.
    pub slot_walk_max: u64,
    /// Does the executor relay a secret-env stdin pipe? `None` = ask it
    /// (`Ready.stdin`) at start and on every wall probe (tests set it).
    pub exec_stdin: Option<bool>,
    /// Does the executor give secret jobs a per-job uid (`Ready.job_uid`,
    /// C2)? `None` = ask it with `exec_stdin` (tests set it).
    pub exec_job_uid: Option<bool>,
    /// The GPUs the executor says jobs may use (`Ready.gpus`, GPU jobs
    /// 0.46.11). `None` = ask it with `exec_stdin` (tests set it).
    pub exec_gpus: Option<Vec<crate::admin::gpu::ReadyGpu>>,
    /// Does the executor read a job's own GPU memory (`Ready.gpu_usage`,
    /// GPU jobs S6)? `None` = ask it with `exec_stdin` (tests set it).
    pub exec_gpu_usage: Option<bool>,
    /// Does the executor hide `gens/` from every unit (`Ready.gens_wall`,
    /// BK-2)? `None` = ask it with `exec_stdin` (tests set it).
    pub exec_gens_wall: Option<bool>,
    /// The machine owner's `cache-gens` switch (`/etc/k2-node/cache-gens.toml`,
    /// read at start; tests set it).
    pub cache_gens: Option<crate::gens::SwitchFile>,
    /// Does the executor give a job unit its `CPUWeight`
    /// (`Ready.cpu_weight`, prd-compute-blacksmith-class-v1 R2)? `None` =
    /// ask it with `exec_stdin` (tests set it).
    pub exec_cpu_weight: Option<bool>,
    /// Does the executor run `network_none` units with working loopback
    /// and make a job's own namespace with dummy interfaces
    /// (`Ready.netns`, 0.46.14)? `None` = ask it with `exec_stdin` (tests
    /// set it).
    pub exec_netns: Option<bool>,
    /// Does the executor wall user namespaces in every unit and run a
    /// `userns` start for the owner (`Ready.userns`, 0.46.18)? `None` =
    /// ask it with `exec_stdin` (tests set it).
    pub exec_userns: Option<bool>,
    /// Does the executor mount a job's checkout at the fixed `/work/src`
    /// (`Ready.fixed_src_mount`, 0.47.6)? `None` = ask it with
    /// `exec_stdin` (tests set it).
    pub exec_fixed_src: Option<bool>,
    /// How long a job waits for its secret env (SE18; tests shorten it).
    pub secret_wait: Duration,
    /// The `k2-node` binary that runs `job-hold` (§5.2): set, jobs not
    /// behind the Linux wall's units are held by a holder process and kept
    /// through updates. macOS nodes (the installed binary); test nodes.
    pub job_holder: Option<PathBuf>,
    /// How long a tenant slot that should open again may take before the
    /// jobs it left running are stopped (C2; tests shorten it).
    pub tenant_adopt_wait: Duration,
    /// iPhone sessions (prd-ios-on-mac-node-0467-v1 S2): the Simulator
    /// service's socket and folders, and the watch's pace.
    pub sim: crate::sim::node_side::SimOptions,
    /// Tests only: a scripted package manager and the host it pretends to
    /// be (both, or neither). A real node never sets them.
    pub pkg_backend: Option<Arc<dyn crate::pkgsys::Backend>>,
    pub pkg_host: Option<crate::pkgsys::HostCtx>,
    /// The node's lanes (C3b asks them through [`lane_secrets::LaneSource`]).
    /// `None`: [`Node::open`] reads root's lanes file
    /// ([`lane_secrets::FileLanes`], `/etc/k2-node-lanes.toml`, C3a). Lane
    /// secrets also need the job wall, so a `--dev` node stays `trust own`
    /// only.
    pub lanes: Option<Arc<dyn lane_secrets::LaneSource>>,
    /// Tests only: Yama `ptrace_scope` as if read (`None` = read /proc).
    pub ptrace_scope: Option<Option<u8>>,
    /// The machine owner's opt-in to the per-job uid pool (admin.toml
    /// `job_uid_pool`, 0.46.10: off by default). `None`: [`Node::open`]
    /// reads admin.toml. Off, the node never offers `job-uid` (whatever the
    /// executor says) and a secret job runs as in 0.46.9.
    pub job_uid_pool: Option<bool>,
    /// The machine owner's opt-in to lane secrets (admin.toml
    /// `lane_secrets`, 0.46.10: off by default). `None`: [`Node::open`]
    /// reads admin.toml. Off, secret env goes only to `trust own` servers
    /// and `lane-secrets` is never offered, whatever the lanes file says.
    pub lane_secrets: Option<bool>,
}

/// The installed `k2-node` this process runs from, when it is one (a test
/// binary isn't): macOS nodes hold their jobs with it.
fn default_job_holder() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    (exe.file_name().is_some_and(|n| n == "k2-node")).then_some(exe)
}

impl NodeOptions {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            dev: false,
            user: current_user(),
            cancel_grace: Duration::from_secs(10),
            config_poll: Duration::from_secs(2),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            offer_every: Duration::from_secs(k2_node_proto::frames::OFFER_SECS),
            ping_every: Duration::from_secs(k2_node_proto::frames::PING_SECS),
            transfer_timeout: Duration::from_secs(1800),
            keep_awake: true,
            use_cgroups: true,
            rss: runner::default_sampler(),
            rss_every: Duration::from_secs(1),
            quiet_wait: crate::jobstat::QUIET_WAIT,
            quiet_poll: crate::jobstat::QUIET_POLL,
            clock: Arc::new(crate::ledger::SystemClock::new()),
            facts: None,
            admin_socket: crate::admin::config::default_socket(),
            health: true,
            wall: None,
            unit_poll: Duration::from_millis(300),
            disk_poll: Duration::from_secs(10),
            disk_free: None,
            slot_walk_max: run::WALK_MAX_ENTRIES,
            exec_stdin: None,
            exec_job_uid: None,
            exec_gpus: None,
            exec_gpu_usage: None,
            exec_gens_wall: None,
            cache_gens: None,
            exec_cpu_weight: None,
            exec_netns: None,
            exec_userns: None,
            exec_fixed_src: None,
            secret_wait: Duration::from_secs(k2_node_proto::secret::NEED_TIMEOUT_SECS),
            job_holder: default_job_holder(),
            tenant_adopt_wait: adopt::TENANT_ADOPT_WAIT,
            sim: crate::sim::node_side::SimOptions::system(),
            pkg_backend: None,
            lanes: None,
            ptrace_scope: None,
            pkg_host: None,
            job_uid_pool: None,
            lane_secrets: None,
        }
    }
}

/// What the executor's `Ready` says it can do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecCaps {
    /// Relays a secret-env stdin pipe.
    pub stdin: bool,
    /// Gives secret jobs a per-job uid.
    pub job_uid: bool,
    /// The GPUs jobs may use.
    pub gpus: Vec<crate::admin::gpu::ReadyGpu>,
    /// Reads a job's own GPU memory (GPU jobs S6).
    pub gpu_usage: bool,
    /// Hides `gens/` from every unit (cache generations, BK-2).
    pub gens_wall: bool,
    /// Gives a job unit its `CPUWeight` (R2).
    pub cpu_weight: bool,
    /// Runs `network_none` units with working loopback and makes a job's
    /// own namespace with dummy interfaces (0.46.14).
    pub netns: bool,
    /// Walls user namespaces in every unit; runs the owner's `--userns`
    /// jobs without that wall (0.46.18).
    pub userns: bool,
    /// Mounts a job's checkout at `/work/src` in its unit (0.47.6).
    pub fixed_src_mount: bool,
    /// Root's `[microvm]` wall says a VM may start now
    /// (`Ready.microvm.ready`; pool PRD S2). No `[microvm]`, an older
    /// executor or any error: false. Never set from the node's own
    /// options or config.
    pub microvm: bool,
}

/// What the executor's `Ready` says it can do. An older one says none of
/// them.
pub async fn probe_exec_caps(admin_socket: &Path) -> ExecCaps {
    let sock = admin_socket.to_path_buf();
    let r = tokio::task::spawn_blocking(move || {
        crate::admin::server::job_request(&sock, &crate::admin::jobs::JobOp::Ready, &[], Duration::from_secs(10))
    })
    .await;
    match r {
        Ok(Ok(crate::admin::jobs::JobAnswer::Ready {
            stdin,
            job_uid,
            gpus,
            gpu_usage,
            gens_wall,
            cpu_weight,
            netns,
            userns,
            microvm,
            fixed_src_mount,
            ..
        })) => ExecCaps {
            stdin,
            job_uid,
            gpus,
            gpu_usage,
            gens_wall,
            cpu_weight,
            netns,
            userns,
            fixed_src_mount,
            microvm: microvm.is_some_and(|m| m.ready),
        },
        _ => ExecCaps::default(),
    }
}

/// How this node walls its jobs (module `wall`). `--dev` (the node runs as
/// a person, its home under theirs) never walls. macOS: Seatbelt when
/// `sandbox-exec` is there. Linux: the executor's job user when it says
/// it's set up; an older executor or no `k2job` means no wall.
pub async fn detect_wall(dev: bool, admin_socket: &Path) -> Wall {
    if dev {
        return Wall::None { why: "--dev: jobs run as the person running k2-node".into() };
    }
    if cfg!(target_os = "macos") {
        return if crate::wall::seatbelt_available() {
            Wall::Seatbelt
        } else {
            Wall::None { why: format!("{} is missing", crate::wall::SANDBOX_EXEC) }
        };
    }
    let sock = admin_socket.to_path_buf();
    let r = tokio::task::spawn_blocking(move || {
        crate::admin::server::job_request(&sock, &crate::admin::jobs::JobOp::Ready, &[], Duration::from_secs(10))
    })
    .await;
    match r {
        Ok(Ok(crate::admin::jobs::JobAnswer::Ready { job_user, .. })) => Wall::JobUser { user: job_user },
        Ok(Ok(other)) => Wall::None { why: format!("the executor answered {other:?}") },
        Ok(Err(e)) => Wall::None { why: format!("{}: {}", e.code, e.message) },
        Err(e) => Wall::None { why: format!("wall check: {e}") },
    }
}

/// V10: what root's executor holds about `node_fp`'s taint mark, after
/// handing it the node's own mark if root doesn't have it yet. `None`
/// without an answer (`--dev`, no executor, an older one): the node's own
/// file then decides alone. Root's mark is copied into the node's file too.
async fn sync_root_taint(opts: &NodeOptions, layout: &Layout, node_fp: &str) -> Option<bool> {
    if opts.dev {
        return None;
    }
    let path = layout.state().join(crate::statement::TAINT_FILE);
    let mine = crate::statement::read_taint(&path).ok().and_then(|f| f.keys.get(node_fp).cloned());
    let op = crate::admin::jobs::JobOp::KeyTaint { node_fp: node_fp.to_string(), mark: mine.as_ref().filter(|m| !m.root_ack).map(|m| m.why.clone()) };
    let sock = opts.admin_socket.clone();
    let r = tokio::task::spawn_blocking(move || crate::admin::server::job_request(&sock, &op, &[], Duration::from_secs(10))).await;
    let tainted = match r {
        Ok(Ok(crate::admin::jobs::JobAnswer::KeyTaint { tainted })) => tainted,
        _ => return None,
    };
    let now = opts.clock.now();
    match (&mine, tainted) {
        (Some(m), true) if !m.root_ack => {
            if let Ok(mut f) = crate::statement::read_taint(&path) {
                if let Some(e) = f.keys.get_mut(node_fp) {
                    e.root_ack = true;
                }
                let _ = crate::statement::write_taint(&path, &f);
            }
        }
        (None, true) => {
            let _ = crate::statement::mark_taint(&path, node_fp, "root's record", now);
        }
        _ => {}
    }
    Some(tainted)
}

/// May this `--dev` node act as walled for sharing (V59), run other
/// servers' jobs with no wall, and run `k2-node servers` without sudo?
/// Only a test node: a DEBUG build (tests and the S5 harness run debug
/// nodes in temp dirs; a release `k2-node` never takes the exemption,
/// `--dev` or not) whose config dir has no `admin.toml` (an installed
/// node always has one: `k2-node admin install` writes it, so even a
/// debug binary pointed at a real install's config never takes it). The
/// installers and service units never pass `--dev` (`tests/cli.rs`).
pub fn dev_test_exemption(dev: bool, config_dir: &std::path::Path) -> bool {
    dev && cfg!(debug_assertions) && !config_dir.join(crate::admin::config::ADMIN_FILE).exists()
}

pub fn current_user() -> String {
    unsafe {
        let pw = libc::getpwuid(libc::geteuid());
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            return std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned();
        }
    }
    std::env::var("USER").unwrap_or_else(|_| "k2node".into())
}

pub fn machine_facts(layout: &Layout) -> MachineFacts {
    let (_, total) = crate::sysinfo::disk(&layout.home);
    MachineFacts {
        cores: crate::sysinfo::cores(),
        mem_bytes: crate::sysinfo::mem_total(),
        disk_total_bytes: total,
        has_battery: crate::sysinfo::power().0,
        is_macos: cfg!(target_os = "macos"),
    }
}

/// Why a running job is being stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StopReason {
    pub state: JobState,
    pub reason: String,
}

struct RunningJob {
    generation: u32,
    cpu_millis: Option<u64>,
    mem_bytes: Option<u64>,
    exclusive: bool,
    stop: watch::Sender<Option<StopReason>>,
    /// Start order (the disk guard stops the newest first).
    seq: u64,
    /// A release-gate job (`Plan.class` gate): the disk guard stops it
    /// only when no other job is left to stop.
    gate: bool,
    /// Its workspace and whether it gets vault secrets (secret-env SE26:
    /// a secret job never shares a uid with another workspace's job).
    workspace: String,
    secret: bool,
    /// How it shares its uid (C2): a secret job of a protocol-9 server
    /// runs as its own pool uid where the node can, else alone.
    uid: k2_node_proto::queue::UidShare,
    /// Its loopback port block (`K2_JOB_PORT_BASE`), unique among running
    /// jobs; none for a stand-in.
    port_block: Option<u16>,
    /// Its run facts say `unit` or `holder`: an update's detach leaves it
    /// running for the next k2-node process (§5.4).
    adoptable: bool,
    /// The Rust channels it resolved (a moving one is never updated under
    /// it, `Toolchains::busy_channels`).
    rust: Vec<String>,
    /// GPU jobs (0.46.11): GPUs it holds (`Plan.gpu`).
    gpus: u32,
    /// When its own time limit ends it (unix seconds; 0.46.13): set at
    /// assign from `max_secs`, then exactly when the process starts. `None`
    /// for stand-ins. The status file's `running_until` (an update's drain).
    ends_by: Option<i64>,
}

/// The latest end of the running jobs whose end is known.
fn running_until(jobs: &HashMap<(Slot, String), RunningJob>) -> Option<i64> {
    jobs.values().filter_map(|j| j.ends_by).max()
}

/// The lowest port block no running job holds (`None`: all taken).
fn free_port_block(jobs: &HashMap<(Slot, String), RunningJob>) -> Option<u16> {
    (0..k2_node_proto::env::JOB_PORT_BLOCKS).find(|b| !jobs.values().any(|j| j.port_block == Some(*b)))
}

/// The machine owner's side, refreshed every poll.
#[derive(Debug, Clone)]
pub struct Local {
    pub policy: Policy,
    pub policy_error: Option<String>,
    pub control: ControlState,
    pub on_battery: bool,
    pub unavailable: Vec<String>,
    pub locks: LockScan,
}

pub struct Node {
    pub opts: NodeOptions,
    pub key: SigningKey,
    pub local: Mutex<Local>,
    pub facts: MachineFacts,
    /// Every connected server, by slot. Solo mode: just the owner (slot 0).
    tenants: RwLock<BTreeMap<Slot, Arc<Tenant>>>,
    /// The controller's persisted narrowing (`narrow.toml`, root-owned;
    /// node admin `policy.narrow`). Applied on top of each session's.
    persisted_narrow: Mutex<NodeLimits>,
    /// Running attempts by `(slot, job_id)`: job ids come from servers, so
    /// they're only unique within one tenant (V48).
    jobs: Mutex<HashMap<(Slot, String), RunningJob>>,
    slots: Mutex<Slots>,
    smoke: Mutex<SmokeLock>,
    pub tools: Mutex<BTreeMap<String, String>>,
    /// What this node is (protocol 7; refreshed with the tools probe).
    pub host: Mutex<k2_node_proto::host::HostFacts>,
    /// Root's package files and what is installed (protocol 7).
    pub pkg: Mutex<pkgreq::PkgCache>,
    /// Package requests waiting for the owner (protocol 7).
    pub pkg_reqs: Mutex<pkgreq::Ledger>,
    cgroups: Option<Cgroups>,
    /// The job wall (fixed for the process; the installer restarts us).
    pub wall: Wall,
    pub status: Mutex<Status>,
    keep_awake: Mutex<Option<tokio::process::Child>>,
    /// One toolchain install at a time (mise and rustup share caches).
    tool_lock: tokio::sync::Mutex<()>,
    /// Nonces of node-answered admin verbs.
    pub admin_nonces: crate::admin::courier::NodeNonces,
    /// One pending-updates refresh at a time (it hits the network).
    pub updates_refreshing: std::sync::atomic::AtomicBool,
    /// CPU samples for the stuck-job watch.
    pub stuck_track: crate::admin::housekeeping::StuckTrack,
    /// Offered self-update builds being received (in memory only).
    pub admin_updates: crate::admin::courier::IncomingUpdates,
    /// The node queue (shared nodes; prd-compute-shared-queue-v1 §7).
    pub fairq: crate::fairq::FairQ,
    /// `k2-node` is shutting down: nothing new starts (queued jobs stay
    /// queued for the next start; new assigns are refused).
    stopping: std::sync::atomic::AtomicBool,
    /// The owner server's own name, as its last `Welcome` gave it
    /// (`controller`): what other servers see when the owner's line has
    /// only an address for a label (a loopback enrol).
    pub owner_name: Mutex<Option<String>>,
    /// Start order of running jobs ([`RunningJob::seq`]).
    job_seq: std::sync::atomic::AtomicU64,
    /// Warm target slots' last measured size and use (module `disk`).
    slot_use: Mutex<HashMap<PathBuf, disk::SlotUse>>,
    /// Warm slots running jobs hold, as the busy-slot pass last saw them.
    slot_holds: Mutex<HashMap<PathBuf, disk::Held>>,
    /// Each tenant's last measured disk use and recent evictions.
    tenant_disk: Mutex<HashMap<Slot, disk::TenantDisk>>,
    /// The executor relays a secret-env stdin pipe (`Ready.stdin`; asked at
    /// start and on every wall probe, so an executor restart is noticed).
    pub exec_stdin: std::sync::atomic::AtomicBool,
    /// The executor gives secret jobs a per-job uid (`Ready.job_uid`, C2;
    /// asked with `exec_stdin`).
    pub exec_job_uid: std::sync::atomic::AtomicBool,
    /// GPU jobs (0.46.11): the GPUs the executor says jobs may use, and
    /// who may (`Ready.gpus`; asked with `exec_stdin`).
    pub exec_gpus: Mutex<Vec<crate::admin::gpu::ReadyGpu>>,
    /// GPU jobs S6: the executor reads a job's own GPU memory
    /// (`Ready.gpu_usage`; asked with `exec_stdin`).
    pub exec_gpu_usage: std::sync::atomic::AtomicBool,
    /// Cache generations (BK-2): the executor hides `gens/` from every unit
    /// (`Ready.gens_wall`; asked with `exec_stdin`). macOS needs no answer:
    /// the node writes the Seatbelt deny itself.
    pub exec_gens_wall: std::sync::atomic::AtomicBool,
    /// R2: the executor gives job units a `CPUWeight` (`Ready.cpu_weight`;
    /// asked with `exec_stdin`). Without it no unit bursts.
    pub exec_cpu_weight: std::sync::atomic::AtomicBool,
    /// 0.46.14: the executor's `Ready.netns` (asked with `exec_stdin`).
    /// Without it a Linux node offers neither `job-network` nor
    /// `netns-dummy`.
    pub exec_netns: std::sync::atomic::AtomicBool,
    /// 0.46.18: the executor's `Ready.userns` (asked with `exec_stdin`).
    /// Without it the node offers no `job-userns`.
    pub exec_userns: std::sync::atomic::AtomicBool,
    /// 0.47.6: the executor's `Ready.fixed_src_mount` (asked with
    /// `exec_stdin`): a walled job with code runs in `/work/src`, the same
    /// path every time, so its warm slot stays warm.
    pub exec_fixed_src: std::sync::atomic::AtomicBool,
    /// Pool microVM jobs (S2): root's `Ready.microvm.ready` (asked with
    /// `exec_stdin`). Only root's answer sets it: no option, no config.
    /// [`Node::microvm_offered`] needs it.
    pub exec_microvm: std::sync::atomic::AtomicBool,
    /// Job caches running jobs hold (module `job_cache`).
    job_caches_busy: Mutex<job_cache::Busy>,
    /// Project build caches jobs have taken (module `project_cache`), by
    /// (slot, job, gen); an eviction holds this lock from its check to the
    /// last delete, and a job takes its caches under it.
    project_cache_users: Mutex<project_cache::Users>,
    /// Which running attempt holds which job cache, by (slot, job, gen):
    /// `finish_job` gives it back.
    job_cache_holds: Mutex<HashMap<(Slot, String, u32), job_cache::Held>>,
    /// Running jobs' git credential helpers (protocol 8), by (slot, job,
    /// gen): `finish_job` drops each (its socket goes with it).
    git_helpers: Mutex<HashMap<(Slot, String, u32), git_access::GitHelper>>,
    /// Protocol 9 (C0): the node key's own facts (epoch, birth, whether the
    /// taint flag existed when it was made).
    pub key_meta: crate::statement::KeyMeta,
    /// The signed self-statement in force ([`crate::statement`]).
    pub statement: Mutex<crate::statement::Current>,
    /// Root's answer about this key's taint mark (V10): `None` = no answer
    /// (no executor, an older one).
    root_taint: Mutex<Option<bool>>,
    /// Receipt v2's start-time facts of running attempts, by (slot, job,
    /// gen): what `finish_job` signs when the plan asked for v2.
    ci_runs: Mutex<HashMap<(Slot, String, u32), k2_node_proto::ci::RunFacts>>,
    /// Build statements: what a running attempt started under (network,
    /// isolation), by (slot, job, gen), for a plan with `provenance`.
    prov_starts: Mutex<HashMap<(Slot, String, u32), provenance::ProvStart>>,
    /// Cache generations (prd-compute-blacksmith-class-v1 §4.1): `None`
    /// unless the owner's switch is on, the wall holds and the probe
    /// passed at start (module `gens_run`).
    pub gens: Option<Arc<crate::gens::Gens>>,
    /// The fork each running attempt holds, by (slot, job, gen).
    gens_forks: Mutex<HashMap<(Slot, String, u32), crate::gens::Fork>>,
    /// Trusted attempts whose main repo the node fetched from its remote
    /// itself (rule 5), by (slot, job, gen).
    own_fetches: Mutex<std::collections::HashSet<(Slot, String, u32)>>,
    /// The egress proxy ports of running Mac no-lan jobs
    /// (prd-compute-mac-no-lan-v1 §5.2).
    egress_ports: Mutex<std::collections::BTreeSet<u16>>,
    /// iPhone sessions on this Mac (module `sim_glue`).
    pub sim: crate::sim::node_side::NodeSim,
    /// Pool microVM jobs: the node's own start records (module `vmrun`).
    pub vm: vmrun::VmRunner,
}

/// The running-jobs key prefix of a stand-in for a lingering unit, and the
/// workspace it stands for (no workspace has that id).
pub(crate) const LINGER_PREFIX: &str = k2_node_proto::queue::LINGER_JOB_PREFIX;
pub(crate) const LINGER_WORKSPACE: &str = "(unknown workspace)";

/// Something that holds a slot until it's confirmed gone ([`Node::hold_lingering`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linger {
    /// The stand-in's name (a unit name or a job folder name).
    pub key: String,
    /// A job unit that may still run.
    pub unit: Option<String>,
    /// A secret attempt's job folder still to delete (all but its 0600 log).
    pub tree: Option<PathBuf>,
}

/// The easy-mode features (prd-compute-easy-mode-0467 §3.2), offered only
/// to a server that speaks protocol 6 ([`Tenant::speaks_easy`]).
/// Protocol 7 (prd-compute-self-serve-environments): offered only to a
/// server that said protocol ≥ 7. `pkg-status` and `pkg-requests` only on
/// a node that can install packages.
pub const HOST_FEATURES: &[&str] = &[
    k2_node_proto::host::FEATURE_HOST_FACTS,
    k2_node_proto::pkgmap::FEATURE_PKG_MAP,
    k2_node_proto::needs::FEATURE_RUST_DEFAULT_COMPONENTS,
];

pub const EASY_FEATURES: &[&str] = &[
    results::FEATURE_TOOLS_USED,
    results::FEATURE_JOB_RESOURCES,
    k2_node_proto::frames::FEATURE_STALL_CPU,
    k2_node_proto::needs::FEATURE_RUST_COMPONENTS,
    // `rust@<channel>+target:<triple>` (0.46.13).
    k2_node_proto::needs::FEATURE_RUST_TARGETS,
    k2_node_proto::needs::FEATURE_TOOLCHAIN_BUDGET,
    k2_node_proto::env::FEATURE_CPU_HINTS,
    k2_node_proto::env::FEATURE_JOB_PORTS,
    // GH#80 (0.46.11): artifact pulls paced by the controller's acks,
    // resumable and cancellable. Any server that knows it may use it.
    results::FEATURE_ARTIFACT_FLOW,
];

/// What this node understands beyond protocol 1 (the offer says it).
pub fn node_features() -> Vec<String> {
    let mut f = vec![
        k2_node_proto::needs::FEATURE_NEEDS.to_string(),
        k2_node_proto::admin::FEATURE_ADMIN.to_string(),
        k2_node_proto::admin::FEATURE_SELF_UPDATE.to_string(),
        k2_node_proto::admin::FEATURE_HEALTH.to_string(),
        k2_node_proto::admin::FEATURE_WALL_RESTART.to_string(),
        results::FEATURE_ARTIFACTS.to_string(),
        k2_node_proto::frames::FEATURE_STALL.to_string(),
    ];
    if crate::packages::installer_present() {
        f.push(k2_node_proto::needs::FEATURE_SYSTEM_PACKAGES.to_string());
    }
    f
}

impl Node {
    /// Open the key, the owner's ledger and pin; mark jobs from another boot.
    pub async fn open(opts: NodeOptions) -> Result<Arc<Self>, String> {
        let mut opts = opts;
        // C3a/C3b: root's lanes file, unless a test set its own lanes. A
        // `--dev` node takes no lanes verb (nothing writes the file) and has
        // no job wall, so it never gives lane secrets either way.
        if opts.lanes.is_none() {
            opts.lanes = Some(Arc::new(lane_secrets::FileLanes::new(roster::lanes_file_for(&opts.layout))));
        }
        // 0.46.10: the machine owner's CI opt-ins (admin.toml), both off by
        // default; a change takes a k2-node restart.
        if opts.job_uid_pool.is_none() || opts.lane_secrets.is_none() {
            let (pool, lanes) = crate::admin::config::ci_opt_ins(&opts.layout.config);
            opts.job_uid_pool.get_or_insert(pool);
            opts.lane_secrets.get_or_insert(lanes);
        }
        let layout = opts.layout.clone();
        layout.ensure()?;
        let key_existed = layout.key().exists();
        let key = crate::identity::load_or_create_key(&layout.key())?;
        // Protocol 9 (C0): the key's facts, made with the key when this
        // build made it (then its taint flag covers its whole life, V10).
        let key_meta = crate::statement::key_meta(&layout.state(), &key, !key_existed, opts.clock.now())?;
        // `servers.owner`: swap the owner's and a slot's files before any
        // is opened (prd-macos-tenant-compute-v1 §6.2).
        owner_swap::apply(&layout, crate::util::now())?;
        let owner = Tenant::open(&layout, OWNER_SLOT)?;
        let wall = match &opts.wall {
            Some(w) => w.clone(),
            None => detect_wall(opts.dev, &opts.admin_socket).await,
        };
        crate::nlog!("job wall: {}{}", wall.label(), match &wall {
            Wall::None { why } => format!(" ({why})"),
            Wall::JobUser { user } => format!(" (jobs run as {user})"),
            Wall::Seatbelt => String::new(),
        });
        // V10: root's copy of this key's taint mark (and a mark the node
        // couldn't hand to root before, handed now).
        let root_taint = sync_root_taint(&opts, &layout, &key_meta.node_fp).await;
        // Phase 1 (C1): this boot's adoptable rows stay open; the rest end.
        let (lingering, adoptable) = tenant::reconcile(&owner, &opts, &wall, true).await?;
        // Tests set `exec_stdin` (and then never probe a real executor).
        let probed = match (&opts.exec_stdin, &wall) {
            (None, Wall::JobUser { .. }) => probe_exec_caps(&opts.admin_socket).await,
            _ => ExecCaps::default(),
        };
        let exec_stdin = opts.exec_stdin.unwrap_or(probed.stdin);
        let exec_job_uid = opts.exec_job_uid.unwrap_or(probed.job_uid);
        let exec_gpus = opts.exec_gpus.clone().unwrap_or(probed.gpus);
        let exec_gpu_usage = opts.exec_gpu_usage.unwrap_or(probed.gpu_usage);
        let exec_gens_wall = opts.exec_gens_wall.unwrap_or(probed.gens_wall);
        if opts.cache_gens.is_none() {
            opts.cache_gens = Some(crate::gens::read_switch(&opts.layout.config));
        }
        let gens_exempt = dev_test_exemption(opts.dev, &layout.config) && matches!(wall, Wall::None { .. });
        let gens = gens_run::open_gens(opts.cache_gens.as_ref().unwrap_or(&Default::default()), &wall, exec_gens_wall, &layout.home, gens_exempt);
        let exec_cpu_weight = opts.exec_cpu_weight.unwrap_or(probed.cpu_weight);
        let exec_netns = opts.exec_netns.unwrap_or(probed.netns);
        let exec_userns = opts.exec_userns.unwrap_or(probed.userns);
        let exec_fixed_src = opts.exec_fixed_src.unwrap_or(probed.fixed_src_mount);
        let facts = opts.facts.clone().unwrap_or_else(|| machine_facts(&layout));
        let policy = Policy::resolve(&config::PolicyFile::default(), &facts)?;
        let cgroups = if opts.use_cgroups { Cgroups::detect() } else { None };
        let node = Arc::new(Self {
            key,
            local: Mutex::new(Local {
                policy,
                policy_error: None,
                control: ControlState { control: Control::Active, by: None, at: None },
                on_battery: false,
                unavailable: vec![],
                locks: LockScan::default(),
            }),
            facts,
            tenants: RwLock::new(BTreeMap::from([(OWNER_SLOT, Arc::new(owner))])),
            persisted_narrow: Mutex::new(NodeLimits::default()),
            jobs: Mutex::new(HashMap::new()),
            slots: Mutex::new(Slots::default()),
            smoke: Mutex::new(SmokeLock::default()),
            tools: Mutex::new(BTreeMap::new()),
            host: Mutex::new(k2_node_proto::host::HostFacts::default()),
            pkg: Mutex::new(pkgreq::PkgCache::default()),
            pkg_reqs: Mutex::new(pkgreq::Ledger::default()),
            cgroups,
            wall,
            status: Mutex::new(Status::default()),
            keep_awake: Mutex::new(None),
            tool_lock: tokio::sync::Mutex::new(()),
            admin_nonces: Default::default(),
            admin_updates: Default::default(),
            stuck_track: Default::default(),
            updates_refreshing: Default::default(),
            fairq: crate::fairq::FairQ::open(&layout)?,
            stopping: std::sync::atomic::AtomicBool::new(false),
            owner_name: Mutex::new(None),
            job_seq: Default::default(),
            slot_use: Mutex::new(HashMap::new()),
            slot_holds: Mutex::new(HashMap::new()),
            tenant_disk: Mutex::new(HashMap::new()),
            exec_stdin: std::sync::atomic::AtomicBool::new(exec_stdin),
            exec_job_uid: std::sync::atomic::AtomicBool::new(exec_job_uid),
            exec_gpus: Mutex::new(exec_gpus),
            exec_gpu_usage: std::sync::atomic::AtomicBool::new(exec_gpu_usage),
            exec_gens_wall: std::sync::atomic::AtomicBool::new(exec_gens_wall),
            exec_cpu_weight: std::sync::atomic::AtomicBool::new(exec_cpu_weight),
            exec_netns: std::sync::atomic::AtomicBool::new(exec_netns),
            exec_userns: std::sync::atomic::AtomicBool::new(exec_userns),
            exec_fixed_src: std::sync::atomic::AtomicBool::new(exec_fixed_src),
            exec_microvm: std::sync::atomic::AtomicBool::new(probed.microvm),
            job_caches_busy: Mutex::new(job_cache::Busy::default()),
            project_cache_users: Mutex::new(HashMap::new()),
            job_cache_holds: Mutex::new(HashMap::new()),
            git_helpers: Mutex::new(HashMap::new()),
            key_meta,
            statement: Mutex::new(Default::default()),
            root_taint: Mutex::new(root_taint),
            ci_runs: Mutex::new(HashMap::new()),
            prov_starts: Mutex::new(HashMap::new()),
            gens,
            gens_forks: Mutex::new(HashMap::new()),
            own_fetches: Mutex::new(Default::default()),
            egress_ports: Mutex::new(Default::default()),
            sim: crate::sim::node_side::NodeSim::new(opts.sim.clone()),
            vm: Default::default(),
            opts,
        });
        node.hold_lingering(OWNER_SLOT, lingering);
        *node.pkg_reqs.lock().unwrap() = pkgreq::Ledger::load(&node);
        crate::pkgsys::NoServices::clear_stale_if_root();
        node.refresh_local(true);
        // Phase 2 (C1): before the queue, the disk guard and the session
        // start (the caller spawns them after `open`), and before the
        // healthy mark, so the update's health gate covers the owner's
        // adoption.
        let owner = node.owner();
        node.adopt_rows(&owner, adoptable).await;
        // C2: tenant slots that won't open again stop their jobs now.
        node.settle_tenant_slots().await;
        node.probe_tools().await;
        {
            let mut s = node.status.lock().unwrap();
            s.version = NODE_VERSION.to_string();
            s.protocol = PROTOCOL;
            s.node_fp = node.key.fingerprint();
            s.caps_hard = node.caps_hard();
            s.wall = node.wall.label().to_string();
            s.network_none = node.wall.network_none();
            s.no_lan = Some(node.no_lan_fact().to_string());
            s.since = crate::util::now();
            s.notes = vec!["idle-based availability is not built yet; idle modes act like always / plugged_in".into()];
        }
        // `probe_tools` above signed the first statement (host facts known).
        node.refresh_statement();
        node.write_status();
        Ok(node)
    }

    pub fn layout(&self) -> &Layout {
        &self.opts.layout
    }

    /// Hard caps: a delegated cgroup leaf, or the job unit's `MemoryMax`.
    pub fn caps_hard(&self) -> bool {
        self.cgroups.is_some() || matches!(self.wall, Wall::JobUser { .. })
    }

    /// The offer's features: the build's plus what the wall gives.
    pub fn features(&self) -> Vec<String> {
        let mut f = node_features();
        if self.wall.is_walled() {
            f.push(k2_node_proto::frames::FEATURE_JOB_WALL.to_string());
        }
        if self.wall.network_none() {
            f.push(k2_node_proto::frames::FEATURE_NETWORK_NONE.to_string());
        }
        // prd-compute-mac-no-lan-v1 §5.7: no-lan jobs here get the internet
        // through their own proxy (the controller says so, not "none").
        if self.no_lan_proxy_ready().is_ok() {
            f.push(k2_node_proto::share::FEATURE_NO_LAN_PROXY.to_string());
        }
        f
    }

    /// Ask the executor again whether it relays a stdin pipe (the wall
    /// probe; an executor restart may have changed it). True when it
    /// changed.
    pub async fn refresh_exec_stdin(&self) -> bool {
        if self.opts.exec_stdin.is_some() || !matches!(self.wall, Wall::JobUser { .. }) {
            return false;
        }
        let ExecCaps { stdin, job_uid, gpus, gpu_usage, gens_wall, cpu_weight, netns, userns, fixed_src_mount, microvm } = probe_exec_caps(&self.opts.admin_socket).await;
        let mut changed = self.exec_stdin.swap(stdin, std::sync::atomic::Ordering::SeqCst) != stdin;
        if self.opts.exec_job_uid.is_none() {
            changed |= self.exec_job_uid.swap(job_uid, std::sync::atomic::Ordering::SeqCst) != job_uid;
        }
        // GPU jobs: an owner's `gpu on|off` (and a self-test that passed
        // since) reaches the offers here, within a probe.
        if self.opts.exec_gpus.is_none() {
            let mut g = self.exec_gpus.lock().unwrap();
            if *g != gpus {
                *g = gpus;
                changed = true;
            }
        }
        if self.opts.exec_gpu_usage.is_none() {
            changed |= self.exec_gpu_usage.swap(gpu_usage, std::sync::atomic::Ordering::SeqCst) != gpu_usage;
        }
        if self.opts.exec_gens_wall.is_none() {
            changed |= self.exec_gens_wall.swap(gens_wall, std::sync::atomic::Ordering::SeqCst) != gens_wall;
        }
        if self.opts.exec_cpu_weight.is_none() {
            changed |= self.exec_cpu_weight.swap(cpu_weight, std::sync::atomic::Ordering::SeqCst) != cpu_weight;
        }
        if self.opts.exec_netns.is_none() {
            changed |= self.exec_netns.swap(netns, std::sync::atomic::Ordering::SeqCst) != netns;
        }
        if self.opts.exec_userns.is_none() {
            changed |= self.exec_userns.swap(userns, std::sync::atomic::Ordering::SeqCst) != userns;
        }
        // Not in the offer: only where this node starts a job's unit.
        if self.opts.exec_fixed_src.is_none() {
            self.exec_fixed_src.store(fixed_src_mount, std::sync::atomic::Ordering::SeqCst);
        }
        // Pool microVM jobs (S2): root's wall may have gone unready (clock,
        // KVM, config); the offer follows within a probe. No override.
        changed |= self.exec_microvm.swap(microvm, std::sync::atomic::Ordering::SeqCst) != microvm;
        changed
    }

    /// 0.46.18: does this node wall user namespaces in its jobs and run its
    /// owner's `--userns` jobs without that wall? Linux job wall and an
    /// executor that says `userns`; never a Mac (no user namespaces).
    pub fn offers_job_userns(&self) -> bool {
        cfg!(target_os = "linux")
            && matches!(self.wall, Wall::JobUser { .. })
            && self.exec_userns.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 0.46.18: why this node won't run `plan`'s `--userns` for `t`, or
    /// `None` (no ask, or it can). Only the node owner's own server
    /// (slot 0) may, never a tenant's, whatever its trust; root checks
    /// the slot again. Checked at assign and again as the job starts.
    pub fn job_userns_refusal(&self, t: &Tenant, plan: &k2_node_proto::frames::Plan) -> Option<(&'static str, String)> {
        use k2_node_proto::userns::codes;
        if !plan.userns {
            return plan.no_addr_filter.then(|| (codes::NO_ADDR_FILTER_INVALID, "--no-addr-filter goes only with --userns".to_string()));
        }
        if !t.is_owner() {
            return Some((
                codes::USERNS_OWNER_ONLY,
                "--userns is only for the node owner's own server: this job's server is a tenant of this node, so its jobs can't make user namespaces here".into(),
            ));
        }
        if plan.no_addr_filter {
            let net = plan.network.as_ref();
            if net.map(|n| n.mode) != Some(k2_node_proto::jobnet::JobNetMode::None) || net.is_some_and(|n| !n.dummies.is_empty()) {
                return Some((codes::NO_ADDR_FILTER_INVALID, "--no-addr-filter goes only with --network none (the job's own namespace, loopback only, no --netns-dummy)".into()));
            }
        }
        if !self.offers_job_userns() {
            return Some((
                codes::USERNS_NEEDS_UPDATE,
                format!("this node can't run a --userns job now (job wall: {}; it needs a 0.46.18 root executor)", self.wall.label()),
            ));
        }
        None
    }

    /// 0.46.14: can this node run a job at `--network none` whatever its
    /// own setting? macOS: the Seatbelt wall (its `none` profile). Linux:
    /// the job wall with an executor that says `netns` (a `network_none`
    /// unit whose loopback works). No wall: never.
    pub fn offers_job_network(&self) -> bool {
        match &self.wall {
            Wall::Seatbelt => true,
            Wall::JobUser { .. } => self.exec_netns.load(std::sync::atomic::Ordering::SeqCst),
            Wall::None { .. } => false,
        }
    }

    /// 0.46.14: can this node make a job's own namespace with dummy
    /// interfaces (`--netns-dummy`)? Linux job wall and an executor whose
    /// namespace self-test passed; never a Mac.
    pub fn offers_netns_dummy(&self) -> bool {
        cfg!(target_os = "linux")
            && matches!(self.wall, Wall::JobUser { .. })
            && self.exec_netns.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 0.46.14: why this node won't run `plan`'s own network ask for `t`
    /// now, or `None` (no ask, or it can): `(code, detail)`. Checked at
    /// assign and again as the job starts; never run with more network.
    pub fn job_network_refusal(
        &self,
        t: &Tenant,
        plan: &k2_node_proto::frames::Plan,
    ) -> Option<(&'static str, String)> {
        use k2_node_proto::jobnet::{self, codes};
        let n = plan.network.as_ref()?;
        if let Err(e) = jobnet::check(n) {
            return Some((codes::JOB_NETWORK_INVALID, format!("--network: {e}")));
        }
        if !t.speaks_gens() {
            return Some((
                codes::JOB_NETWORK_UNAVAILABLE,
                "this server never saw job-network offered here (protocol 10)".into(),
            ));
        }
        if !self.offers_job_network() {
            return Some((
                codes::JOB_NETWORK_UNAVAILABLE,
                format!("this node can't run a job at --network none now (job wall: {}; an older root executor?); it never runs it with more network", self.wall.label()),
            ));
        }
        if !n.dummies.is_empty() && !self.offers_netns_dummy() {
            return Some((
                codes::JOB_NETWORK_UNAVAILABLE,
                "--netns-dummy: this node can't make a job's own network namespace (Linux job wall with a 0.46.15 root executor only; Macs can't)".into(),
            ));
        }
        None
    }

    /// Why this node won't take a secret-env job of `t` now (SE16, SE17),
    /// or `None`: Linux job-user wall, a server speaking protocol ≥ 4 whose
    /// trust is `own` (the owner, or its `servers.toml` line) or, for a
    /// protocol-9 server, whose lane here allows secrets (C3b, V24:
    /// [`Node::lane_secret_refusal`]), for a tenant the per-tenant wall on,
    /// and an executor that relays stdin. The plan's half (the lane's
    /// isolation) is [`Node::secret_plan_refusal`].
    pub fn secret_env_refusal(&self, t: &Tenant) -> Option<(&'static str, &'static str)> {
        use k2_node_proto::secret::codes;
        if !cfg!(target_os = "linux") {
            return Some((codes::LINUX_ONLY, "secret env runs only on Linux nodes in this release"));
        }
        if !matches!(self.wall, Wall::JobUser { .. }) {
            return Some((codes::NEEDS_WALL, "secret env needs the job wall (sudo k2-node setup)"));
        }
        if t.protocol() < k2_node_proto::frames::PROTOCOL_SECRETS {
            return Some((codes::NEEDS_UPDATE, "this server is too old for secret env"));
        }
        if !t.is_owner() {
            let own = t.share().is_some_and(|s| s.entry.trust == k2_node_proto::share::Trust::Own);
            if !own {
                if let Some(r) = self.lane_secret_refusal(t) {
                    return Some(r);
                }
            }
            if !t.tenant_wall.load(std::sync::atomic::Ordering::SeqCst) {
                return Some((codes::NEEDS_WALL, "secret env for another server needs the per-tenant wall"));
            }
        }
        if !self.exec_stdin.load(std::sync::atomic::Ordering::SeqCst) {
            return Some((codes::NEEDS_UPDATE, "the node's root executor can't pass secret env yet (update k2-node)"));
        }
        None
    }

    /// Review B-M2 / B-H1: what may still run, or still lie on disk, as a
    /// slot's uid: a job unit the last k2-node process left (maybe still
    /// stopping) and/or a secret attempt's tree a delete hasn't removed yet.
    /// Until each is confirmed gone (`Status` says the unit is; then the
    /// tree delete succeeds), its slot holds a stand-in that counts as a
    /// running secret job of an unknown workspace, so neither a secret job
    /// nor another workspace's job starts beside it (SE26). Fail closed:
    /// while the executor can't answer or the delete fails, the hold stays
    /// and both are tried again.
    pub(crate) fn hold_lingering(self: &Arc<Self>, slot: Slot, items: Vec<Linger>) {
        if items.is_empty() {
            return;
        }
        {
            let mut jobs = self.jobs.lock().unwrap();
            for it in &items {
                jobs.insert(
                    (slot, format!("{LINGER_PREFIX}{}", it.key)),
                    RunningJob {
                        generation: 0,
                        cpu_millis: Some(0),
                        mem_bytes: Some(0),
                        exclusive: false,
                        stop: watch::channel(None).0,
                        seq: 0,
                        gate: false,
                        workspace: LINGER_WORKSPACE.to_string(),
                        secret: true,
                        uid: Default::default(),
                        port_block: None,
                        adoptable: false,
                        rust: Vec::new(),
                        gpus: 0,
                        ends_by: None,
                    },
                );
                self.fairq.set_lingering(slot, &it.key, true);
            }
        }
        self.jobs_changed();
        let node = self.clone();
        tokio::spawn(async move {
            let mut left = items;
            let mut passes = 0u32;
            while !left.is_empty() {
                let mut still = Vec::new();
                for mut it in left {
                    if let Some(u) = it.unit.clone() {
                        let gone = match node.job_op(crate::admin::jobs::JobOp::Status { unit: u.clone() }, vec![], Duration::from_secs(30)).await {
                            Ok(crate::admin::jobs::JobAnswer::Status(s)) => !s.loaded || s.active_state == "inactive" || s.active_state == "failed",
                            _ => false,
                        };
                        if gone {
                            it.unit = None;
                        } else if passes % 100 == 99 {
                            // Ask again now and then (an executor restart).
                            let _ = node.job_op(crate::admin::jobs::JobOp::Release { unit: u }, vec![], Duration::from_secs(60)).await;
                        }
                    }
                    // A tree goes only once nothing runs that could write it.
                    if it.unit.is_none() {
                        if let Some(root) = it.tree.clone() {
                            let (sock, walled) = (node.opts.admin_socket.clone(), matches!(node.wall, Wall::JobUser { .. }));
                            let r = tokio::task::spawn_blocking(move || disk::delete_secret_tree(&sock, walled, slot, &root)).await;
                            match r {
                                Ok(Ok(())) => it.tree = None,
                                Ok(Err(e)) if passes % 100 == 0 => crate::nlog!("slot {slot}: a secret attempt's folder isn't deleted yet ({e}); the slot stays held"),
                                _ => {}
                            }
                        }
                    }
                    if it.unit.is_none() && it.tree.is_none() {
                        node.release_lingering(slot, &it.key);
                    } else {
                        still.push(it);
                    }
                }
                left = still;
                passes += 1;
                if !left.is_empty() {
                    tokio::time::sleep(node.opts.unit_poll.max(Duration::from_millis(100))).await;
                }
            }
        });
    }

    /// A stand-in's unit and tree are gone: free the slot (and the smoke
    /// lock when nothing else runs, as a job's end does).
    fn release_lingering(&self, slot: Slot, key: &str) {
        let empty = {
            let mut jobs = self.jobs.lock().unwrap();
            jobs.remove(&(slot, format!("{LINGER_PREFIX}{key}")));
            jobs.is_empty()
        };
        if empty {
            self.smoke.lock().unwrap().release();
        }
        self.fairq.set_lingering(slot, key, false);
        crate::nlog!("{key}: gone; slot {slot} is free again");
        self.jobs_changed();
    }

    /// SE26: may a job of `ws` in `slot` (`secret`: it gets vault secrets)
    /// start beside the jobs running now? `Some(reason)` when not.
    pub(crate) fn secret_isolation_wait(&self, slot: Slot, ws: &str, secret: bool, uid: k2_node_proto::queue::UidShare) -> Option<String> {
        use k2_node_proto::queue::UidShare;
        let jobs = self.jobs.lock().unwrap();
        let blocked = k2_node_proto::queue::uid_blocks(
            cfg!(target_os = "macos"),
            (slot, ws, secret, uid),
            jobs.iter().map(|((s, _), j)| (*s, j.workspace.as_str(), j.secret, j.uid)),
        );
        if blocked {
            return Some(k2_node_proto::secret::codes::ISOLATION_WAIT.to_string());
        }
        // C2: the slot's pool is full.
        let own = jobs.iter().filter(|((s, _), j)| *s == slot && j.uid == UidShare::Own).count() as u32;
        (uid == UidShare::Own && own >= k2_node_proto::share::JOB_UID_POOL).then(|| k2_node_proto::share::blocked::JOB_UID_POOL_BUSY.to_string())
    }

    /// What a Seatbelt profile closes (macOS): the node's own state, the
    /// executor's, the owner's config, people's homes and the keychains.
    pub fn seatbelt_deny(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let l = self.layout();
        let dirs = vec![
            l.state(),
            l.run(),
            l.config.clone(),
            crate::admin::config::default_state_dir(),
            crate::wall::homes_root().to_path_buf(),
            PathBuf::from("/Library/Keychains"),
            PathBuf::from("/private/var/root"),
            // The Simulator user's home and its socket: jobs share this
            // node's uid, so only the wall keeps them off it (§3.3).
            self.sim.opts.root.root.clone(),
        ];
        (dirs, vec![self.opts.admin_socket.clone(), self.sim.opts.socket.clone()])
    }

    /// One job-wall op on the executor (Linux), off the async runtime.
    pub async fn job_op(&self, op: crate::admin::jobs::JobOp, fds: Vec<std::os::fd::OwnedFd>, timeout: Duration) -> Result<crate::admin::jobs::JobAnswer, String> {
        let sock = self.opts.admin_socket.clone();
        tokio::task::spawn_blocking(move || {
            use std::os::fd::AsRawFd;
            let raw: Vec<i32> = fds.iter().map(|f| f.as_raw_fd()).collect();
            let r = crate::admin::server::job_request(&sock, &op, &raw, timeout);
            drop(fds);
            r
        })
        .await
        .map_err(|e| format!("executor call: {e}"))?
        .map_err(|e| format!("{}: {}", e.code, e.message))
    }

    /// Linux wall: have the executor give a job-written tree back to the
    /// node user (blocking; admin `gc` and the slot sweep). Only a tree
    /// of `slot`'s, never through a link (the executor checks). No-op
    /// otherwise.
    pub fn reclaim_blocking(&self, slot: Slot, p: &Path) {
        if matches!(self.wall, Wall::JobUser { .. }) && p.exists() {
            let op = crate::admin::jobs::JobOp::Reclaim { path: p.to_path_buf(), slot };
            if let Err(e) = crate::admin::server::job_request(&self.opts.admin_socket, &op, &[], Duration::from_secs(600)) {
                crate::nlog!("reclaim {}: {}: {}", p.display(), e.code, e.message);
            }
        }
    }


    pub fn now(&self) -> i64 {
        self.opts.clock.now()
    }

    pub fn job_env_base(&self) -> Vec<(String, String)> {
        vec![
            ("PATH".into(), crate::util::base_path(&self.layout().home)),
            ("HOME".into(), self.layout().git_home().display().to_string()),
            ("CARGO_HOME".into(), self.layout().toolchains().join("cargo").display().to_string()),
            ("RUSTUP_HOME".into(), self.layout().toolchains().join("rustup").display().to_string()),
            ("LANG".into(), "C".into()),
        ]
    }

    /// The toolchain layer for this node's home.
    pub fn toolchains(&self) -> crate::toolchain::Toolchains {
        crate::toolchain::Toolchains::new(&self.layout().home, self.job_env_base())
    }

    pub async fn probe_tools(self: &Arc<Self>) {
        let mut tools = crate::sysinfo::probe_tools(&self.job_env_base()).await;
        tools.extend(self.toolchains().installed_tools());
        *self.tools.lock().unwrap() = tools;
        // Protocol 7: host facts and the package view, off the async path.
        let me = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            me.refresh_host();
            me.refresh_pkg_cache();
            // Protocol 9: a fact the statement carries may have changed
            // (kernel, distro, ptrace_scope).
            me.refresh_statement();
        })
        .await;
        self.notify_offers();
    }

    // ── local state ─────────────────────────────────────────────────

    /// Re-read policy, control, power and locks. Applies `stopped` and
    /// `on_owner_return = pause_now` to running jobs.
    pub fn refresh_local(&self, check_power: bool) {
        let layout = self.layout().clone();
        let (policy, policy_error) = match config::read_policy_file(&layout.policy()).and_then(|f| Policy::resolve(&f, &self.facts)) {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e)),
        };
        let control = config::read_control(&layout.control());
        let persisted = crate::admin::policy::read_narrow(&layout.config);
        let now = self.now();
        let mut l = self.local.lock().unwrap();
        let before = (l.control.control, l.unavailable.clone(), l.policy_error.clone(), l.locks.clone());
        if let Some(p) = policy {
            l.policy = p;
        }
        l.policy_error = policy_error.clone();
        match persisted {
            Ok(n) => {
                let changed = *self.persisted_narrow.lock().unwrap() != n;
                *self.persisted_narrow.lock().unwrap() = n;
                if changed {
                    self.notify_offers();
                }
            }
            // An unreadable narrow file is fail-closed like the policy.
            Err(e) => l.policy_error = Some(e),
        }
        match control {
            // Root's public marker of an unfinished owner change holds new
            // work whatever the file says (verification L3): an active
            // control reads as draining until the change is over.
            Ok(mut c) if c.control == Control::Active && crate::admin::owner::change_in_progress(&layout.config) => {
                c.control = Control::Draining;
                c.by = Some("k2-node servers.owner (in progress)".into());
                l.control = c;
            }
            Ok(c) => l.control = c,
            Err(e) => {
                // Unreadable control = stopped for new work; say why.
                l.policy_error = Some(e);
            }
        }
        if check_power {
            l.on_battery = crate::sysinfo::power().1;
        }
        let mut un = Vec::new();
        match l.policy.availability {
            AvailabilityMode::PluggedIn | AvailabilityMode::IdleAndPluggedIn if l.on_battery => un.push(refusal::ON_BATTERY.to_string()),
            AvailabilityMode::Window => {
                let (wd, min) = config::local_weekday_minute(now);
                if !config::in_window(&l.policy.window, wd, min) {
                    un.push(refusal::OUTSIDE_WINDOW.to_string());
                }
            }
            _ => {}
        }
        l.unavailable = un;
        let owned = self.smoke.lock().unwrap().owned();
        // A smoke lock a killed k2-node left (round 3) isn't a foreign lock.
        if let (Some(p), false) = (l.policy.write_smoke_lock.as_deref(), owned) {
            if locks::clear_stale_smoke(p) {
                crate::nlog!("removed {p}: a k2-node that's no longer running left it");
            }
        }
        l.locks = locks::scan(&l.policy.foreign_locks, l.policy.write_smoke_lock.as_deref(), owned, now);
        let after = (l.control.control, l.unavailable.clone(), l.policy_error.clone(), l.locks.clone());
        let stop_all = l.control.control == Control::Stopped;
        let pause_now = l.policy.on_owner_return == OnOwnerReturn::PauseNow && !l.unavailable.is_empty();
        let pause_reason = l.unavailable.first().cloned();
        drop(l);
        if stop_all {
            self.stop_all(JobState::Interrupted, refusal::LOCAL_STOPPED);
        } else if pause_now {
            self.stop_all(JobState::Interrupted, pause_reason.as_deref().unwrap_or(refusal::OUTSIDE_WINDOW));
        }
        if before != after {
            self.notify_offers();
            self.write_status();
        }
    }

    fn effective_control(&self, l: &Local) -> Control {
        if l.policy_error.is_some() {
            Control::Paused
        } else {
            l.control.control
        }
    }

    /// The caps `t`'s server sees: the policy, narrowed by its session
    /// and by the persisted narrowing.
    fn caps(&self, t: &Tenant, l: &Local) -> (u64, u64, u32) {
        let session = t.narrow.lock().unwrap().clone();
        let persisted = self.persisted_narrow.lock().unwrap().clone();
        let mut cpu = l.policy.cpu_cap_millis(self.facts.cores);
        let mut mem = l.policy.mem_cap_bytes;
        let mut par = l.policy.max_parallel;
        for n in [session, persisted] {
            if let Some(c) = n.cpu_millis {
                cpu = cpu.min(c);
            }
            if let Some(m) = n.mem_bytes {
                mem = mem.min(m);
            }
            if let Some(p) = n.max_parallel {
                par = par.min(p.max(1));
            }
        }
        (cpu, mem, par)
    }

    /// What every running job (all tenants) holds.
    fn used(&self, cap_cpu: u64, cap_mem: u64, par: u32) -> (u64, u64, u32, bool) {
        let jobs = self.jobs.lock().unwrap();
        let share = |cap: u64| cap / par.max(1) as u64;
        // A running iPhone session reserves its share too (IR-8).
        let cpu: u64 = jobs.values().map(|j| j.cpu_millis.unwrap_or_else(|| share(cap_cpu))).sum::<u64>() + self.sim.reserved_millicpu();
        let mem: u64 = jobs.values().map(|j| j.mem_bytes.unwrap_or_else(|| share(cap_mem))).sum::<u64>() + self.sim.reserved_bytes();
        (cpu, mem, jobs.len() as u32, jobs.values().any(|j| j.exclusive))
    }

    /// Jobs that look stuck (no output, no CPU for 30 min): an alert in
    /// health, never a kill (node admin S9).
    pub fn stuck_jobs(&self) -> Vec<k2_node_proto::health::StuckJob> {
        crate::admin::housekeeping::stuck_jobs(self)
    }

    /// The leftover check's inputs (0.46.16): the job-facing roots, and a
    /// mark per live job (one a runner holds, or whose ledger row is still
    /// open). The ledger's pid is the job's group; its leader's start isn't
    /// kept there (a report only: a reused id can only hide a leftover).
    pub fn leftover_inputs(&self) -> (Vec<PathBuf>, Vec<crate::jobtree::Mark>) {
        let roots = vec![self.layout().home.clone(), self.layout().tenants_root()];
        let mut marks = Vec::new();
        let running: Vec<(Slot, String, u32)> = self.jobs.lock().unwrap().iter().map(|((slot, id), j)| (*slot, id.clone(), j.generation)).collect();
        for t in self.tenants() {
            let mut live: Vec<(String, u32)> = running.iter().filter(|(s, _, _)| *s == t.slot).map(|(_, id, g)| (id.clone(), *g)).collect();
            let l = t.ledger.lock().unwrap();
            for r in l.non_terminal().unwrap_or_default() {
                if !live.iter().any(|(id, g)| *id == r.job_id && *g == r.generation) {
                    live.push((r.job_id.clone(), r.generation));
                }
            }
            for (id, g) in live {
                let pgid = l.pid(&id, g).ok().flatten().unwrap_or(0) as i32;
                marks.push(crate::jobtree::Mark { root: t.paths.job_dir(&id, g), job_id: id, pgid, leader_start: None });
            }
        }
        (roots, marks)
    }

    /// Remove idle warm slots (not busy, untouched since `cutoff`), under
    /// the slot lock so no lease races the delete. (dir, bytes freed).
    pub fn gc_slots(&self, cutoff: i64) -> Vec<(PathBuf, u64)> {
        let slots = self.slots.lock().unwrap();
        let mut out = Vec::new();
        for t in self.tenants() {
            let Ok(rd) = std::fs::read_dir(t.paths.cache()) else { continue };
            for project in rd.flatten() {
                // A link is never a project or a slot (review A-disk 1).
                if !project.file_type().is_ok_and(|f| f.is_dir()) {
                    continue;
                }
                let key = project.file_name().to_string_lossy().into_owned();
                let Ok(inner) = std::fs::read_dir(project.path()) else { continue };
                for e in inner.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let Some(n) = name.strip_prefix("target-").and_then(|n| n.parse::<u32>().ok()) else { continue };
                    if slots.is_busy(&key, n) || !e.file_type().is_ok_and(|f| f.is_dir()) {
                        continue;
                    }
                    let m = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
                    if m.is_none_or(|t| t.as_secs() as i64 > cutoff) {
                        continue;
                    }
                    let bytes = du(&e.path());
                    self.reclaim_blocking(t.slot, &e.path());
                    if std::fs::remove_dir_all(e.path()).is_ok() {
                        slots.forget(&project.path(), n);
                        disk::remove_slot_meta(&project.path(), n);
                        out.push((e.path(), bytes));
                    }
                }
            }
        }
        out
    }

    /// The process is about to stop: from now on nothing new starts. Call
    /// before stopping the running jobs, or the capacity they free starts
    /// queued work during the shutdown.
    pub fn begin_shutdown(&self) {
        self.stopping.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn is_stopping(&self) -> bool {
        self.stopping.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Stop every running job (the machine owner's stop, pause-now,
    /// shutdown).
    pub fn stop_all(&self, state: JobState, reason: &str) {
        for j in self.jobs.lock().unwrap().values() {
            if j.stop.borrow().is_none() {
                j.stop.send_replace(Some(StopReason { state, reason: reason.to_string() }));
            }
        }
    }

    /// Every running job id (all tenants), sorted.
    pub fn running_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.jobs.lock().unwrap().keys().map(|(_, id)| id.clone()).collect();
        v.sort();
        v
    }

    /// A running job's process started: its own time limit now ends it at
    /// `deadline` (the status file says so, for an update's drain).
    pub(crate) fn job_ends_by(&self, slot: Slot, job: &str, deadline: i64) {
        if let Some(j) = self.jobs.lock().unwrap().get_mut(&(slot, job.to_string())) {
            j.ends_by = Some(deadline);
        }
        self.write_status();
    }

    fn jobs_changed(&self) {
        self.fairq.kick.notify_one();
        self.notify_offers();
        self.notify_ship();
        let running = !self.jobs.lock().unwrap().is_empty();
        self.update_keep_awake(running);
        self.write_status();
    }

    fn update_keep_awake(&self, running: bool) {
        if !self.opts.keep_awake {
            return;
        }
        let mut g = self.keep_awake.lock().unwrap();
        if running && g.is_none() {
            let cmd = if cfg!(target_os = "macos") {
                Some(("/usr/bin/caffeinate", vec!["-i", "-s"]))
            } else {
                crate::sysinfo::which("systemd-inhibit", &[("PATH".into(), "/usr/bin:/bin".into())]).map(|_| {
                    ("systemd-inhibit", vec!["--what=sleep", "--why=k2 compute job", "--mode=block", "sleep", "infinity"])
                })
            };
            if let Some((prog, args)) = cmd {
                let mut c = tokio::process::Command::new(prog);
                c.args(args).env_clear().env("PATH", "/usr/bin:/bin").kill_on_drop(true);
                c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
                *g = c.spawn().ok();
            }
        } else if !running {
            *g = None; // kill_on_drop
        }
    }

    // ── status ──────────────────────────────────────────────────────

    pub fn set_status_state(&self, state: &str, route: Option<String>, err: Option<String>) {
        {
            let mut s = self.status.lock().unwrap();
            if s.state != state {
                s.since = crate::util::now();
            }
            s.state = state.to_string();
            if route.is_some() || state != "online" {
                s.route = route;
            }
            if err.is_some() || state == "online" {
                s.last_error = err;
            }
        }
        self.write_status();
    }

    /// The status file: the node, its owner server and every running job.
    pub fn write_status(&self) {
        let pin = self.owner().pin.lock().unwrap().clone();
        let l = self.local.lock().unwrap().clone();
        let mut running = self.running_ids();
        let mut until = running_until(&self.jobs.lock().unwrap());
        // iPhone sessions count as running: an update or drain waits for
        // them, up to their lease's end (IR-7).
        for (id, ends) in self.sim.running() {
            running.push(id);
            until = Some(until.map_or(ends as i64, |u| u.max(ends as i64)));
        }
        let mut s = self.status.lock().unwrap();
        s.name = pin.as_ref().map(|p| p.name.clone());
        s.node_id = pin.as_ref().map(|p| p.node_id.clone());
        s.controller = pin.as_ref().map(|p| p.controller_label());
        s.controller_fp = pin.as_ref().map(|p| p.controller_fp.clone());
        s.sas = pin.as_ref().filter(|p| !p.confirmed && !p.revoked).map(|p| p.sas.clone());
        s.running = running;
        s.running_until = until;
        s.control = self.effective_control(&l).as_str().to_string();
        s.control_by = l.control.by.clone();
        s.policy_error = l.policy_error.clone();
        s.unavailable = l.unavailable.clone();
        s.holding_lock = l.locks.holding.clone();
        s.stale_locks = l.locks.stale.clone();
        s.no_lan = Some(self.no_lan_fact().to_string());
        s.no_lan_proxies = self.egress_ports.lock().unwrap().len() as u32;
        s.updated_at = crate::util::now();
        if s.state.is_empty() {
            s.state = if pin.is_none() { "unenrolled".into() } else { "connecting".into() };
        }
        let snapshot = s.clone();
        drop(s);
        if let Err(e) = crate::status::write(&self.layout().status(), &snapshot) {
            crate::nlog!("status: {e}");
        }
    }

    // ── housekeeping ────────────────────────────────────────────────

    /// Delete job trees 24 h after they ended, ledger rows after 14 days.
    pub async fn janitor_pass(&self) {
        let now = self.now();
        let git = Git::find(&self.layout().git_home(), &crate::util::base_path(&self.layout().home));
        for t in self.tenants() {
            // 0.46.20: the folders named by a raw project key go once (`warm`).
            self.drop_raw_key_folders(&t).await;
            let rows = t.ledger.lock().unwrap().all().unwrap_or_default();
            for r in rows {
                let ended = match r.ended_at {
                    Some(e) if r.state.is_terminal() && !r.cleaned && now - e > 24 * 3600 => e,
                    _ => continue,
                };
                let _ = ended;
                // A row from before the arrival checks (review B F5) whose
                // id or key isn't a plain name: its folders are left alone.
                if !k2_node_proto::frames::valid_job_id(&r.job_id) {
                    let _ = t.ledger.lock().unwrap().mark_cleaned(&r.job_id, r.generation);
                    continue;
                }
                let dir = t.paths.job_dir(&r.job_id, r.generation);
                if matches!(self.wall, Wall::JobUser { .. }) && dir.exists() {
                    // The job user's files come back to us before git and rm.
                    let _ = self.job_op(crate::admin::jobs::JobOp::Reclaim { path: dir.clone(), slot: t.slot }, vec![], Duration::from_secs(600)).await;
                }
                if let (Some(g), Some(src)) = (&git, r.plan.src.as_ref().filter(|s| k2_node_proto::frames::valid_project_key(&s.project_key))) {
                    g.worktree_remove(&t.paths.mirror(&t.folder_key(&r.plan.workspace_id, &src.project_key)), &dir.join("src")).await;
                }
                let _ = std::fs::remove_dir_all(&dir);
                let _ = t.ledger.lock().unwrap().mark_cleaned(&r.job_id, r.generation);
            }
            let _ = t.ledger.lock().unwrap().prune(now - 14 * 24 * 3600);
            crate::artifacts::sweep(&t.paths.artifacts(), now);
        }
    }

    /// Background loops: config poll, power, tools, janitor, the queue.
    pub fn spawn_background(self: &Arc<Self>) {
        crate::fairq::spawn(self);
        self.spawn_disk_guard();
        self.spawn_sim();
        // Another server's queue waits while its wall isn't there (or it's
        // over its disk budget); the `team` disk scan (V74).
        self.spawn_tenant_wall_watch(Duration::from_secs(60));
        let node = self.clone();
        tokio::spawn(async move {
            // 0.46.20: right after start, not only at the first janitor pass.
            for t in node.tenants() {
                node.drop_raw_key_folders(&t).await;
            }
            let mut n = 0u64;
            loop {
                tokio::time::sleep(node.opts.config_poll).await;
                n += 1;
                let power = n % 5 == 0;
                node.refresh_local(power);
                if n % 300 == 0 {
                    node.probe_tools().await;
                }
                if n % 1800 == 0 {
                    node.janitor_pass().await;
                }
                if n % 5 == 0 {
                    node.write_status();
                }
                if n % 15 == 0 {
                    node.pkg_sweep();
                }
                crate::admin::housekeeping::process_gc_request(&node).await;
            }
        });
    }
}

fn du(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| du(&e.path())).sum()).unwrap_or(0)
}

#[cfg(test)]
mod wall_tests {
    use super::*;

    /// The offer says what the wall gives; an unwalled node says nothing.
    #[tokio::test]
    async fn features_follow_the_wall() {
        for (wall, job_wall, net) in [
            (Wall::None { why: "t".into() }, false, false),
            (Wall::Seatbelt, true, true),
            (Wall::JobUser { user: "k2job".into() }, true, true),
        ] {
            let d = crate::util::temp_dir("feat");
            let mut o = NodeOptions::new(Layout::new(d.join("home"), d.join("cfg")));
            o.dev = true;
            o.health = false;
            o.keep_awake = false;
            o.use_cgroups = false;
            o.wall = Some(wall.clone());
            let n = Node::open(o).await.unwrap();
            let f = n.features();
            assert_eq!(f.iter().any(|x| x == k2_node_proto::frames::FEATURE_JOB_WALL), job_wall, "{wall:?}");
            assert_eq!(f.iter().any(|x| x == k2_node_proto::frames::FEATURE_NETWORK_NONE), net, "{wall:?}");
            assert_eq!(n.caps_hard(), matches!(wall, Wall::JobUser { .. }), "only the unit (or a leaf) is a hard cap");
            let s = crate::status::read(&n.layout().status()).unwrap();
            assert_eq!((s.wall.as_str(), s.network_none), (wall.label(), net));
        }
    }

    /// prd-compute-mac-no-lan-v1 §5.7: `no-lan-proxy` is offered, and the
    /// status says `proxy`, only on a Seatbelt Mac with a job-egress binary
    /// whose owner left `mac_no_lan` at its default; Linux says `n/a`.
    #[tokio::test]
    async fn the_no_lan_proxy_feature_follows_the_mac_the_binary_and_the_switch() {
        for (wall, bin, policy, want) in [
            (Wall::Seatbelt, true, "", if cfg!(target_os = "macos") { "proxy" } else { "n/a" }),
            (Wall::Seatbelt, true, "mac_no_lan = \"none\"\n", if cfg!(target_os = "macos") { "none" } else { "n/a" }),
            (Wall::Seatbelt, false, "", if cfg!(target_os = "macos") { "none" } else { "n/a" }),
            (Wall::None { why: "t".into() }, true, "", if cfg!(target_os = "macos") { "none" } else { "n/a" }),
        ] {
            let d = crate::util::temp_dir("nolan-feat");
            let mut o = NodeOptions::new(Layout::new(d.join("home"), d.join("cfg")));
            std::fs::create_dir_all(&o.layout.config).unwrap();
            std::fs::write(o.layout.policy(), policy).unwrap();
            o.dev = true;
            o.health = false;
            o.keep_awake = false;
            o.use_cgroups = false;
            o.wall = Some(wall.clone());
            o.job_holder = bin.then(|| PathBuf::from("/nonexistent-k2/k2-node"));
            let n = Node::open(o).await.unwrap();
            let offered = n.features().iter().any(|x| x == k2_node_proto::share::FEATURE_NO_LAN_PROXY);
            assert_eq!(offered, want == "proxy", "{wall:?} bin={bin} policy={policy:?}");
            assert_eq!(n.no_lan_fact(), want, "{wall:?} bin={bin} policy={policy:?}");
            let s = crate::status::read(&n.layout().status()).unwrap();
            assert_eq!(s.no_lan.as_deref(), Some(want));
        }
    }

    /// The status file says when the running jobs' own time limits end them
    /// (root's update drain waits that long); a job without a known end
    /// (a stand-in) adds nothing, and the process start sets the exact end.
    #[tokio::test]
    async fn the_status_says_when_the_running_jobs_end() {
        let d = crate::util::temp_dir("ends-by");
        let mut o = NodeOptions::new(Layout::new(d.join("home"), d.join("cfg")));
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        let n = Node::open(o).await.unwrap();
        let until = || crate::status::read(&n.layout().status()).unwrap().running_until;
        assert_eq!(until(), None, "nothing runs");
        let job = |ends_by: Option<i64>| RunningJob {
            generation: 1,
            cpu_millis: Some(100),
            mem_bytes: Some(1 << 20),
            exclusive: false,
            stop: watch::channel(None).0,
            seq: 0,
            gate: false,
            workspace: "w".into(),
            secret: false,
            uid: Default::default(),
            port_block: None,
            adoptable: false,
            rust: Vec::new(),
            gpus: 0,
            ends_by,
        };
        let now = n.now();
        n.jobs.lock().unwrap().insert((OWNER_SLOT, "standin".into()), job(None));
        n.write_status();
        assert_eq!(until(), None, "a stand-in has no end");
        n.jobs.lock().unwrap().insert((OWNER_SLOT, "short".into()), job(Some(now + 600)));
        n.jobs.lock().unwrap().insert((1, "long".into()), job(Some(now + 4 * 3600)));
        n.write_status();
        assert_eq!(until(), Some(now + 4 * 3600), "the longest running job's end, every server's");
        n.job_ends_by(OWNER_SLOT, "short", now + 5 * 3600);
        assert_eq!(until(), Some(now + 5 * 3600), "its process start sets its exact end");
        n.job_ends_by(OWNER_SLOT, "gone", now + 9 * 3600);
        assert_eq!(until(), Some(now + 5 * 3600), "a job no longer running changes nothing");
    }

    /// Review B-M2: a unit the last k2-node left holds its slot as a running
    /// secret job of an unknown workspace until `Status` says it's gone;
    /// while the executor can't say (here: no executor), the hold stays.
    #[tokio::test]
    async fn a_lingering_unit_holds_its_slot_until_confirmed_gone() {
        let d = crate::util::temp_dir("linger");
        let mut o = NodeOptions::new(Layout::new(d.join("home"), d.join("cfg")));
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.admin_socket = d.join("no-executor.sock");
        o.unit_poll = Duration::from_millis(20);
        let n = Node::open(o).await.unwrap();
        assert_eq!(n.secret_isolation_wait(OWNER_SLOT, "ws-a", true, Default::default()), None, "nothing runs yet");
        n.hold_lingering(OWNER_SLOT, vec![Linger { key: "k2job-old-g1.service".into(), unit: Some("k2job-old-g1.service".into()), tree: None }]);
        for (ws, secret) in [("ws-a", true), ("ws-a", false), ("ws-b", false)] {
            assert_eq!(
                n.secret_isolation_wait(OWNER_SLOT, ws, secret, Default::default()).as_deref(),
                Some(k2_node_proto::secret::codes::ISOLATION_WAIT),
                "{ws} secret={secret}: held beside a lingering unit"
            );
        }
        // Another slot is another uid on Linux; macOS runs every slot as one.
        assert_eq!(n.secret_isolation_wait(1, "ws-a", true, Default::default()).is_some(), cfg!(target_os = "macos"));
        assert_eq!(n.running_by_tenant().get(&OWNER_SLOT), Some(&vec!["lingering:k2job-old-g1.service".to_string()]));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(n.secret_isolation_wait(OWNER_SLOT, "ws-b", false, Default::default()).is_some(), "no Status answer: still held (fail closed)");
    }

    /// Review B-H1 round 2: a secret attempt's folder that can't be deleted
    /// holds its slot, and the hold clears (smoke lock too) once the delete
    /// succeeds; the 0600 log stays.
    #[tokio::test]
    async fn an_undeleted_secret_tree_holds_its_slot_until_it_goes() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::util::temp_dir("linger-tree");
        let mut o = NodeOptions::new(Layout::new(d.join("home"), d.join("cfg")));
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.unit_poll = Duration::from_millis(20);
        let n = Node::open(o).await.unwrap();
        let root = n.layout().job_dir("sj", 1);
        std::fs::create_dir_all(root.join("home/.cargo")).unwrap();
        std::fs::write(root.join("home/.cargo/credentials.toml"), "k2test-secret-cred").unwrap();
        std::fs::write(root.join("log"), "journal").unwrap();
        // Something the node can't delete yet. As a user: a folder with no
        // write bit. As root (permissions don't bind root): an immutable
        // file (chattr +i), as the VM drill did. Either way the first
        // delete must fail, or this test proves nothing.
        let root_user = unsafe { libc::geteuid() } == 0;
        let pinned = root.join("home/.cargo/credentials.toml");
        let block = |on: bool| {
            if root_user {
                let st = std::process::Command::new("chattr").arg(if on { "+i" } else { "-i" }).arg(&pinned).status().expect("chattr (e2fsprogs) runs");
                assert!(st.success(), "chattr {} failed: this filesystem can't hold an immutable file", if on { "+i" } else { "-i" });
            } else {
                std::fs::set_permissions(root.join("home/.cargo"), std::fs::Permissions::from_mode(if on { 0o500 } else { 0o700 })).unwrap();
            }
        };
        block(true);
        assert!(disk::delete_secret_tree(&d.join("none.sock"), false, OWNER_SLOT, &root).is_err(), "the blocked delete must fail (root: {root_user})");
        n.hold_lingering(OWNER_SLOT, vec![Linger { key: "sj-g1".into(), unit: None, tree: Some(root.clone()) }]);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(n.secret_isolation_wait(OWNER_SLOT, "ws-b", false, Default::default()).is_some(), "a failed delete keeps the slot held");
        block(false);
        let t0 = std::time::Instant::now();
        while n.secret_isolation_wait(OWNER_SLOT, "ws-b", false, Default::default()).is_some() {
            assert!(t0.elapsed() < Duration::from_secs(10), "the hold never cleared");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let left: Vec<String> = std::fs::read_dir(&root).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, vec!["log".to_string()]);
        assert!(n.running_by_tenant().is_empty());
    }

    #[tokio::test]
    async fn dev_mode_never_walls() {
        let w = detect_wall(true, Path::new("/nonexistent.sock")).await;
        assert!(matches!(w, Wall::None { .. }), "{w:?}");
    }

    /// Solo mode is one tenant, the owner, on today's paths; another
    /// tenant opens beside it with its own ledger and none of its jobs.
    #[tokio::test]
    async fn solo_is_the_owner_alone_and_tenants_open_beside_it() {
        let d = crate::util::temp_dir("tenants");
        let mut o = NodeOptions::new(Layout::new(d.join("home"), d.join("cfg")));
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.wall = Some(Wall::None { why: "t".into() });
        let n = Node::open(o).await.unwrap();
        assert_eq!(n.tenants().iter().map(|t| t.slot).collect::<Vec<_>>(), vec![0]);
        assert!(n.tenant(1).is_none());
        let owner = n.owner();
        assert_eq!(owner.paths.ledger(), n.layout().ledger());
        let t = n.add_tenant(1).await.unwrap();
        assert!(Arc::ptr_eq(&t, &n.add_tenant(1).await.unwrap()), "opening twice returns the same tenant");
        assert_eq!(n.tenants().iter().map(|t| t.slot).collect::<Vec<_>>(), vec![0, 1]);
        assert_ne!(owner.ledger_id(), t.ledger_id());
        assert!(n.running_by_tenant().is_empty());
    }

    fn assign_for(job: &str, node_id: &str, argv: &[&str]) -> k2_node_proto::frames::Assign {
        let plan = k2_node_proto::frames::Plan {
            class: None,
            session_id: None,
            est_secs: None,
            est_p90_secs: None,
            ws_max_running: None,
            job_id: job.into(),
            node_id: node_id.into(),
            workspace_id: "ws-1".into(),
            workspace_label: "k2".into(),
            requested_by: "agent:k2".into(),
            argv: argv.iter().map(|s| s.to_string()).collect(),
            env: Default::default(),
            cwd: None,
            limits: k2_node_proto::frames::JobLimits { max_secs: 60, cpu_millis: None, mem_bytes: None, disk_bytes: 0, log_cap_bytes: 1 << 20 },
            src: None,
            exclusive: false,
            created_at: 1,
            needs: vec![],
            artifacts: vec![],
            stall_secs: None,
            secret_env: Vec::new(),
            tier: None,
            cache: None,
            src_path: None, submitter: None, submitter_max_running: None, packages: Vec::new(), git_access: Vec::new(), receipt_v: None, gpu: None, gpu_mem: None, cache_commit: None, cache_ref: None, setup: Vec::new(), cpus_burst: None, provenance: None,
            network: None,
            userns: false,
            no_addr_filter: false,
            vm: None,
            with: Vec::new(),
        };
        let fence = k2_node_proto::frames::Fence { job_id: job.into(), attempt: 1, generation: 1, plan_digest: plan.digest().unwrap() };
        k2_node_proto::frames::Assign { fence, plan }
    }

    async fn ended(t: &Tenant, job: &str) -> crate::ledger::Row {
        for _ in 0..200 {
            if let Some(r) = t.ledger.lock().unwrap().get(job, 1).unwrap() {
                if r.state.is_terminal() && r.receipt.is_some() {
                    return r;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{job} on slot {} never ended", t.slot);
    }

    /// V48 at the node: job ids are only unique per server. The owner and
    /// a tenant run the same job id and generation at once, each in its
    /// own dirs, journal and ledger; a tenant's cancel and plans reach
    /// only its own jobs (W7's node half).
    #[tokio::test]
    async fn the_same_job_id_from_two_servers_runs_apart() {
        let d = crate::util::temp_dir("tenant-jobs");
        let layout = Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\ndisk_floor_gb = 0\n").unwrap();
        let pin = |node_id: &str| {
            let k = SigningKey::generate().unwrap();
            crate::identity::Pin {
                controller_fp: k.fingerprint(),
                controller_public_key_pem: k.spki_pem(),
                routes: vec![],
                node_id: node_id.into(),
                name: "mini-1".into(),
                enrolled_at: 1,
                sas: "000 000".into(),
                revoked: false,
                revoked_reason: None,
                labels: Default::default(),
                confirmed: true,
            }
        };
        layout.tenant(1).ensure_state().unwrap();
        crate::identity::write_pin(&layout.tenant(0).pin(), &pin("node-a")).unwrap();
        crate::identity::write_pin(&layout.tenant(1).pin(), &pin("node-b")).unwrap();
        let mut o = NodeOptions::new(layout.clone());
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.cancel_grace = Duration::from_millis(300);
        o.wall = Some(Wall::None { why: "t".into() });
        o.facts = Some(MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
        let n = Node::open(o).await.unwrap();
        let owner = n.owner();
        let t1 = n.add_tenant(1).await.unwrap();

        // A plan naming another server's node id is refused (never runs).
        assert_eq!(n.on_assign(&t1, assign_for("x", "node-a", &["/bin/echo", "x"])), None);
        assert!(t1.ledger.lock().unwrap().get("x", 1).unwrap().is_none());

        // Both servers are approved, speak protocol 3 and have a session
        // (a stand-in channel), as S1 sets up; the queue starts both.
        let share = |label: &str| {
            let limits = k2_node_proto::share::ShareLimits { max_running: 2, ..k2_node_proto::share::ShareLimits::new_server(k2_node_proto::share::Trust::Own, false) };
            Some(crate::fairq::ShareInfo { label: label.into(), limits, status: k2_node_proto::share::ServerStatus::Active })
        };
        n.fairq.set_share(0, share("a"));
        n.fairq.set_share(1, share("b"));
        n.fairq.set_protocol(0, Some(3));
        n.fairq.set_protocol(1, Some(3));
        let (tx0, _rx0) = tokio::sync::mpsc::channel(256);
        let (tx1, _rx1) = tokio::sync::mpsc::channel(256);
        owner.hub.attach(tx0);
        t1.hub.attach(tx1);
        let long = ["/bin/sh", "-c", "echo owner; sleep 30"];
        assert_eq!(n.on_assign(&owner, assign_for("j", "node-a", &long)), Some(("j".into(), 1)));
        assert_eq!(n.on_assign(&t1, assign_for("j", "node-b", &["/bin/sh", "-c", "echo tenant; sleep 30"])), Some(("j".into(), 1)));
        n.fairq.tick(&n);
        let running = n.running_by_tenant();
        assert_eq!((running.get(&0), running.get(&1)), (Some(&vec!["j".to_string()]), Some(&vec!["j".to_string()])), "{running:?}");

        // Both have printed (each into its own journal) before the cancel.
        let printed = |t: &Tenant, word: &str| std::fs::read(t.paths.journal("j", 1)).is_ok_and(|b| String::from_utf8_lossy(&b).contains(word));
        for _ in 0..200 {
            if printed(&owner, "owner") && printed(&t1, "tenant") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(printed(&owner, "owner") && printed(&t1, "tenant"), "both jobs started");

        // The tenant cancels "j": its own ends, the owner's keeps running.
        n.cancel(&t1, "j", 1, "cancelled");
        let r = ended(&t1, "j").await;
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Cancelled, Some("cancelled")));
        let o_row = owner.ledger.lock().unwrap().get("j", 1).unwrap().unwrap();
        assert!(!o_row.state.is_terminal(), "the owner's j survived the tenant's cancel: {:?}", o_row.state);
        assert_eq!(n.running_by_tenant().get(&0), Some(&vec!["j".to_string()]));

        // Each wrote its own journal, in its own place.
        let tj = std::fs::read(t1.paths.journal("j", 1)).unwrap();
        assert!(String::from_utf8_lossy(&tj).contains("tenant") && !String::from_utf8_lossy(&tj).contains("owner"));
        assert!(t1.paths.journal("j", 1).starts_with(layout.state().join("tenants/1")));
        assert!(t1.paths.job_dir("j", 1).starts_with(layout.tenants_root().join("1")) && t1.paths.job_dir("j", 1).exists());
        assert!(owner.paths.journal("j", 1) == layout.job_dir("j", 1).join("log") && owner.paths.journal("j", 1).exists());

        n.cancel(&owner, "j", 1, "cancelled");
        assert_eq!(ended(&owner, "j").await.state, JobState::Cancelled);
        assert!(n.running_ids().is_empty());
    }
}
