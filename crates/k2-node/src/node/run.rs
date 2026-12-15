//! One job's life: toolchains, the spawn behind the wall, the wait (exit,
//! stop, timeout, stall, memory), artifacts, and the finish (receipt,
//! ledger). Paths, the journal and the ledger are the job's tenant's; unit
//! and cgroup names use its per-slot key (V48).
//!
//! The tenant wall (S3a/S3m): a non-owner server's job runs only behind a
//! wall that keeps it from the other servers' (V59): on Linux as its own
//! user (`k2job-<slot>`, the executor's `[tenants]`), on macOS (own
//! servers only, 0.46.3) in its own Seatbelt profile. Its network is the
//! narrower of the node policy's and its share's (V65), its caches and
//! sccache socket are its slot's (V63), and nothing it wrote is read by
//! the node until its unit is gone.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use k2_node_proto::crypto;
use k2_node_proto::frames::{Assign, ExitInfo, Frame, JobState, Receipt, ReceiptLog, SignedReceipt, SrcRan};
use k2_node_proto::refusal;
use k2_node_proto::results::Outputs;
use k2_node_proto::share::{codes, Network, Trust};
use tokio::sync::watch;

use k2_node_proto::queue::UidShare;

use super::adopt::{HeldFacts, LeaseFacts, RunFacts, RunKind, DETACH, RUN_V};
use super::{Node, StopReason, Tenant};
use crate::cgroup::Leaf;
use crate::spool;
use crate::journal::JournalWriter;
use crate::paths::safe_relative;
use crate::runner::{self, JobDirs};
use crate::slots::Lease;
use crate::wall::Wall;
use k2_brand::CLI_NAME;

/// A job's stdout or stderr, read by the journal pumps.
type OutPipe = Box<dyn tokio::io::AsyncRead + Unpin + Send>;

/// A running job: our child (no wall / Seatbelt), a unit (Linux wall),
/// or a `job-hold` process's (macOS, test nodes; §5.2).
pub(super) enum Proc {
    /// `start`: the leader's start time (the job-end sweep's group rule).
    Local { child: tokio::process::Child, pgid: i32, leaf: Option<Leaf>, start: Option<u64> },
    /// `cg`: the unit's cgroup dir under `/sys/fs/cgroup`, once the
    /// executor said it (CE-14, the CE-10 stall rule). `rc`: the
    /// `job-exec` shim's rc file, when it records the exit there.
    Unit { unit: String, last: Option<crate::admin::jobs::UnitStatus>, cg: Option<PathBuf>, rc: Option<PathBuf> },
    /// `facts` as the holder said them once (never re-read). `gone`: the
    /// holder ended without an `exit.json`; `timeout`: it stopped the job
    /// at its own deadline.
    Holder { facts: crate::hold::HoldFacts, dir: PathBuf, gone: bool, timeout: bool },
}

/// `failed/exit_unknown`: a job this process started whose end it can't
/// prove (infra: retried when the job allows it). An adopted job's ends
/// `interrupted/node_update` instead.
pub const EXIT_UNKNOWN: &str = "exit_unknown";

/// `failed/node_selfcheck` (GH#88, 0.46.20): the `job-exec` shim's own
/// check failed before the job's command ran (the rc file's `check`). The
/// node's job sandbox, not the job: infrastructure, held against the node.
pub const SELFCHECK_FAILED: &str = "node_selfcheck";

/// The detail (and log line) of a [`SELFCHECK_FAILED`] end.
pub(super) fn selfcheck_text(check: &str) -> String {
    let what = match check {
        crate::wall::CHECK_LOOPBACK => "its loopback check (a listener on 127.0.0.1 in the job's port block got no answer)",
        crate::wall::CHECK_SYSCALL_WALL => "its syscall wall couldn't be put up",
        _ => "its own sandbox check",
    };
    format!("nothing of the job ran: the node's job sandbox failed {what}. This is the node, not the job: run it on another node; the node's owner sees why in the job's log")
}

/// The detail (and log line) of an end whose exit nobody can prove.
pub(super) fn unknown_exit_detail(adopted: bool, why: &str) -> String {
    let when = if adopted { " after a k2-node update" } else { "" };
    format!("the job's exit is unknown{when} ({why}); it is not reported as done. Rerun it")
}

/// A unit job's exit, as far as it is proven: the `job-exec` shim's rc
/// file first (it survives systemd forgetting the unit), else systemd's
/// own record of the main process (`ExecMainCode` 1, 2 or 3). `None`:
/// unknown, never a default.
pub(super) fn unit_exit(s: &crate::admin::jobs::UnitStatus, rc: Option<&Path>) -> Option<ExitInfo> {
    if let Some(x) = rc.and_then(crate::wall::read_rc) {
        return Some(x);
    }
    s.exit().map(|(code, signal)| ExitInfo { code, signal })
}

/// SIGKILL a job's process group the node recorded, never its own group
/// or pid, never pgid 0 or 1 (the node user can only signal its own
/// processes).
pub(super) fn kill_job_group(pgid: i32) {
    let own = unsafe { (libc::getpid(), libc::getpgrp()) };
    if pgid > 1 && pgid != own.0 && pgid != own.1 {
        runner::signal_group(pgid, libc::SIGKILL);
    }
}

impl Proc {
    /// The process group (0 for a unit: the executor signals it).
    fn pgid(&self) -> i32 {
        match self {
            Proc::Local { pgid, .. } => *pgid,
            Proc::Unit { .. } => 0,
            Proc::Holder { facts, .. } => facts.pgid,
        }
    }

    /// What marks this job's processes for the job-end sweep
    /// ([`crate::jobtree`]): its group and session while the leader is gone
    /// or still its own, its `K2_COMPUTE_JOB`, its folder. A unit's job has
    /// no group of the node's (its cgroup holds it).
    pub(super) fn mark(&self, job_id: &str, root: &Path) -> crate::jobtree::Mark {
        let (pgid, leader_start) = match self {
            Proc::Local { pgid, start, .. } => (*pgid, *start),
            Proc::Holder { facts, .. } => (facts.pgid, facts.job_start),
            Proc::Unit { .. } => (0, None),
        };
        crate::jobtree::Mark { job_id: job_id.to_string(), root: root.to_path_buf(), pgid, leader_start }
    }

    fn needs_rss_sampler(&self) -> bool {
        matches!(self, Proc::Local { leaf: None, .. } | Proc::Holder { .. })
    }

    /// It ended at its time limit while no node watched (the unit's
    /// `RuntimeMaxSec`, or the holder's own deadline).
    fn timed_out(&self) -> bool {
        match self {
            Proc::Holder { timeout, .. } => *timeout,
            Proc::Unit { last: Some(s), .. } => s.result == "timeout",
            _ => false,
        }
    }

    fn holder_gone(&self) -> bool {
        matches!(self, Proc::Holder { gone: true, .. })
    }

    /// Where the job's memory and CPU are read.
    fn usage_source(&self) -> crate::jobstat::Source {
        use crate::jobstat::Source;
        match self {
            Proc::Local { leaf: Some(l), .. } => Source::Cgroup(l.dir.clone()),
            Proc::Local { leaf: None, pgid, .. } => Source::Group(*pgid),
            Proc::Unit { cg: Some(c), .. } => Source::Cgroup(c.clone()),
            Proc::Unit { cg: None, .. } => Source::None,
            Proc::Holder { facts, .. } => Source::Group(facts.pgid),
        }
    }

    /// Was anything in the job OOM-killed? (V24.) Read before the leaf or
    /// the unit goes away.
    fn oom(&self) -> bool {
        match self {
            Proc::Local { leaf: Some(l), .. } => std::fs::read_to_string(l.dir.join("memory.events"))
                .map(|t| crate::admin::jobs::parse_oom_kills(&t) > 0)
                .unwrap_or(false),
            Proc::Local { leaf: None, .. } | Proc::Holder { .. } => false,
            Proc::Unit { last, .. } => last.as_ref().is_some_and(|s| s.oom()),
        }
    }

    fn cleanup(&self) {
        if let Proc::Local { leaf: Some(l), .. } = self {
            l.remove();
        }
    }
}

/// Where a job's stdout or stderr comes from.
pub(super) enum OutSrc {
    Pipe(OutPipe),
    Spool(spool::Tail),
}

/// What the spool tailers do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TailCmd {
    Run,
    /// The job is over: read to the end, flush everything.
    Finish,
    /// k2-node stops for an update: record how far the journal got (whole
    /// lines only) and stop reading; the next process reads on (§5.4).
    Detach,
}

/// Everything [`Node::supervise`] needs about one started job.
pub(super) struct Live {
    pub dirs: JobDirs,
    pub cwd: PathBuf,
    pub target: PathBuf,
    pub src_ran: Option<SrcRan>,
    pub lease: Option<Lease>,
    pub proc: Proc,
    pub outs: Vec<(OutSrc, k2_node_proto::frames::LogStream)>,
    pub journal: JournalWriter,
    pub redactor: Option<Arc<k2_redact::Redactor>>,
    pub mem_limit: u64,
    pub easy: bool,
    pub tools_used: std::collections::BTreeMap<String, String>,
    pub deadline: std::time::Instant,
    pub facts: Option<Arc<Mutex<RunFacts>>>,
    /// An adopted job that already ended while no node watched (or whose
    /// holder is gone): end it this way at once, with this detail.
    pub preset: Option<StopReason>,
    pub preset_detail: Option<String>,
    pub adopted: bool,
    /// GPU jobs: the leased GPU's PCI address (the host stamps read its
    /// busy %). An adopted job: none.
    pub gpu: Option<String>,
    /// CE-19: the host as it started, read before the spawn (its quiet
    /// verdict is the job's `K2_QUIET_HOST`); the steal window fills in
    /// after. An adopted job, or an older server's: none.
    pub host_start: Option<k2_node_proto::results::HostSample>,
    /// A Mac no-lan job's egress proxy (prd-compute-mac-no-lan-v1).
    pub egress: Option<super::egress_run::EgressRun>,
}

/// One spool tailer's inputs.
pub(super) struct TailCtx {
    t: Arc<Tenant>,
    journal: Arc<Mutex<JournalWriter>>,
    last: Arc<AtomicU64>,
    t0: std::time::Instant,
    stream: k2_node_proto::frames::LogStream,
    facts: Option<Arc<Mutex<RunFacts>>>,
    cmd: watch::Receiver<TailCmd>,
    job: String,
    gen: u32,
    tail: spool::Tail,
}

/// Pump one pipe (a secret job's or an unspooled one's) into the journal.
fn spawn_pipe_pump(
    mut pipe: OutPipe,
    stream: k2_node_proto::frames::LogStream,
    j: Arc<Mutex<JournalWriter>>,
    tenant: Arc<Tenant>,
    last: Arc<AtomicU64>,
    t0: std::time::Instant,
    red: Option<Arc<k2_redact::Redactor>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; k2_node_proto::frames::MAX_LOG_CHUNK];
        // SE23: a secret job's output is stream-redacted before
        // the journal (a value split across reads is caught).
        let mut sr = red.as_ref().map(|r| r.stream());
        // Line-atomic journal (0.46.7): whole lines only, so
        // stdout and stderr never interleave mid-line; a partial
        // line goes after LINE_IDLE quiet or at LINE_MAX bytes.
        let mut lines = LineBuf::default();
        let flush = |b: &[u8]| {
            if !b.is_empty() {
                let _ = j.lock().unwrap().append(stream, b);
                tenant.ship.notify_one();
            }
        };
        loop {
            let read = if lines.pending() { tokio::time::timeout(LINE_IDLE, pipe.read(&mut buf)).await } else { Ok(pipe.read(&mut buf).await) };
            match read {
                Err(_) => flush(&lines.take_all()),
                Ok(Ok(0)) | Ok(Err(_)) => break,
                Ok(Ok(n)) => {
                    let out: std::borrow::Cow<[u8]> = match sr.as_mut() {
                        Some(s) => std::borrow::Cow::Owned(s.push(&buf[..n])),
                        None => std::borrow::Cow::Borrowed(&buf[..n]),
                    };
                    flush(&lines.push(&out));
                    last.store(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                }
            }
        }
        if let Some(s) = sr.as_mut() {
            let rest = s.finish();
            flush(&lines.push(&rest));
        }
        flush(&lines.take_all());
        drop(sr);
        lines.wipe();
        k2_redact::wipe(&mut buf);
    })
}

/// The `mem_cap` detail: the cap and how to ask for more.
pub fn mem_cap_detail(cap: u64) -> String {
    let gb = cap as f64 / (1u64 << 30) as f64;
    format!("stopped: the job used more than its memory limit of {gb:.1} GB ({} MiB, its --mem or the node's share); ask for more with --mem", cap >> 20)
}

/// [`mem_cap_detail`] with the peak the node measured (CE-14): "… used
/// 25.3G of 24.0G at its peak".
pub fn mem_cap_detail_used(cap: u64, peak: Option<u64>) -> String {
    match peak {
        Some(p) => format!("{} (used {} of {} at its peak)", mem_cap_detail(cap), crate::jobstat::gib(p), crate::jobstat::gib(cap)),
        None => mem_cap_detail(cap),
    }
}

/// Protocol 7 (§4.5): the host facts as node-set job variables.
pub fn with_host_env(mut env: Vec<(String, String)>, h: &k2_node_proto::host::HostFacts) -> Vec<(String, String)> {
    use k2_node_proto::env as e;
    let vars = [(e::ENV_NODE_OS, h.os.clone()), (e::ENV_NODE_DISTRO, h.distro.clone()), (e::ENV_NODE_DISTRO_VERSION, h.distro_version.clone()), (e::ENV_NODE_PKG, h.pkg.clone().unwrap_or_default())];
    env.retain(|(k, _)| !vars.iter().any(|(v, _)| v == k));
    for (k, v) in vars {
        if !v.is_empty() {
            env.push((k.to_string(), v));
        }
    }
    env
}

/// How a Mac's `no-lan` came out for one job (prd-compute-mac-no-lan-v1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacNoLan {
    /// Not a Mac no-lan job.
    No,
    /// Its own egress proxy on this port.
    Proxy(u16),
    /// `none` instead: the owner's `mac_no_lan = "none"`, or no proxy here.
    AsNone(String),
    /// `none` instead: its proxy couldn't start (never `on`).
    ProxyFailed(String),
}

/// 0.46.14: the job-log line for a job that asked for its own network
/// (`--network none`, `--netns-dummy`): what it has and what fails. `mac`:
/// the Seatbelt `none` (loopback is the Mac's).
pub fn asked_network_line(n: &k2_node_proto::jobnet::JobNet, mac: bool) -> String {
    const FAILS: &str = "no DNS, so downloads from crates.io, npm, PyPI or GitHub fail (fetch them in an earlier job into a --cache)";
    if mac {
        return format!("network: none (this job asked, --network none): no remote IP and {FAILS}. Loopback stays open, and on a Mac that includes the Mac's own services");
    }
    let mut s = format!("network: none (this job asked, --network none): a network namespace of its own, loopback only; {FAILS}");
    if !n.dummies.is_empty() {
        // 0.46.17: root adds the IPv4 default route through the first
        // dummy (`admin::netns::make_argvs`); a dummy drops what it gets.
        s.push_str(&format!(
            ". Dummy interfaces, up: {} (IPv4 default route via {}, which leads nowhere: nothing leaves the namespace)",
            n.dummies
                .iter()
                .map(k2_node_proto::jobnet::Dummy::line)
                .collect::<Vec<_>>()
                .join(", "),
            n.dummies[0].name
        ));
    }
    s
}

/// The job-log line for a job's network (`None` when it's full). Says
/// which setting closed it (the node's policy, or the owner's share for
/// this server) and what fails, so a missing DNS isn't a mystery.
/// `mac`: a Mac no-lan job's proxy, or why it got `none`.
pub fn network_line(network: Network, by_policy: bool, mac: &MacNoLan) -> Option<String> {
    const FAILS: &str = "no DNS, so downloads from crates.io, npm, PyPI or GitHub fail";
    match (network, mac) {
        (Network::On, _) => None,
        (Network::NoLan, MacNoLan::Proxy(port)) => Some(format!(
            "network: no-lan: this job reaches the internet over TCP through the node's proxy (HTTPS_PROXY=http://127.0.0.1:{port}), not the node's local network. Loopback is open. The job has no DNS of its own (the proxy resolves). UDP and plain HTTP aren't carried; tools that ignore HTTPS_PROXY (git over ssh, SwiftPM binary downloads, Java without -Dhttps.proxyHost) fail with \"Operation not permitted\". To check from inside the job: echo $K2_JOB_PROXY (set only behind this proxy)"
        )),
        (Network::NoLan, _) => Some("network: no-lan: this job reaches the internet but not the node's local network (the node owner's setting for this server)".into()),
        (Network::None, MacNoLan::ProxyFailed(why)) => Some(format!(
            "network: none: the no-lan proxy couldn't start ({why}), so this job has no network ({FAILS}). Run it again, or on a Linux node"
        )),
        (Network::None, MacNoLan::AsNone(why)) => Some(format!(
            "network: none: the node's owner set this server's share here to no-lan, and this Mac gives no-lan jobs no network ({why}), so this job has no network at all ({FAILS}). Run it on a Linux node (no-lan keeps the internet there), or ask the node's owner (k2-node servers limits <server> --network on)"
        )),
        (Network::None, _) if by_policy => Some(format!(
            "network: none: this node's policy keeps jobs off the network, loopback only ({FAILS}). Its owner sets network in policy.toml; or run the job on another node"
        )),
        (Network::None, _) => Some(format!(
            "network: none: the node's owner keeps this server's jobs off the network here, loopback only ({FAILS}). Run the job on another node, or ask the node's owner (k2-node servers limits <server> --network on)"
        )),
    }
}

/// CE-15 + loopback ports (0.46.7): the job's CPUs as thread-count hints
/// (each only when the plan's env doesn't set it: a caller's `--env` or a
/// controller's hint wins), `K2_JOB_CPUS`, and its own port block. R2
/// (protocol 10): `K2_JOB_CPUS_MAX`, the most CPUs it may use (its burst,
/// else the same as `K2_JOB_CPUS`); the hints stay the guarantee.
pub fn with_job_hints(
    mut env: Vec<(String, String)>,
    plan_env: &std::collections::BTreeMap<String, String>,
    cpus: u64,
    cpus_max: Option<u64>,
    port_block: Option<u16>,
) -> Vec<(String, String)> {
    use k2_node_proto::env as e;
    use k2_node_proto::gens::ENV_JOB_CPUS_MAX;
    let cpus = cpus.max(1).to_string();
    env.retain(|(k, _)| k != e::ENV_JOB_CPUS && k != ENV_JOB_CPUS_MAX && k != e::ENV_JOB_PORT_BASE && k != e::ENV_JOB_PORT_COUNT);
    env.push((e::ENV_JOB_CPUS.into(), cpus.clone()));
    if let Some(m) = cpus_max {
        env.push((ENV_JOB_CPUS_MAX.into(), m.max(1).to_string()));
    }
    for v in e::CPU_HINT_VARS {
        if !plan_env.contains_key(*v) {
            env.retain(|(k, _)| k != v);
            env.push((v.to_string(), cpus.clone()));
        }
    }
    if let Some(b) = port_block {
        let base = e::JOB_PORT_FIRST + b * e::JOB_PORT_BLOCK;
        env.push((e::ENV_JOB_PORT_BASE.into(), base.to_string()));
        env.push((e::ENV_JOB_PORT_COUNT.into(), e::JOB_PORT_BLOCK.to_string()));
    }
    env
}

/// The start stamp's quiet verdict into the job's env (0.46.13):
/// `K2_QUIET_HOST`, and `K2_QUIET_HOST_WHY` when not quiet
/// ([`crate::jobstat::quiet_env`]). Node-set: replaces any earlier pair.
pub fn with_quiet_env(mut env: Vec<(String, String)>, start: &k2_node_proto::results::HostSample) -> Vec<(String, String)> {
    use k2_node_proto::env::{ENV_QUIET_HOST, ENV_QUIET_HOST_WHY};
    env.retain(|(k, _)| k != ENV_QUIET_HOST && k != ENV_QUIET_HOST_WHY);
    env.extend(crate::jobstat::quiet_env(start));
    env
}

/// A partial line goes to the journal after this long without more bytes
/// (a prompt or a progress bar still shows).
pub const LINE_IDLE: Duration = Duration::from_millis(200);
/// A line this long goes to the journal without its newline.
pub const LINE_MAX: usize = 64 * 1024;

/// One stream's bytes held to a line end (0.46.7: line-atomic logs, so a
/// machine-readable line is never split by the other stream's bytes).
#[derive(Default)]
pub struct LineBuf {
    held: Vec<u8>,
}

impl LineBuf {
    /// Add bytes; returns what may go to the journal now: everything up
    /// to the last newline, or all of it once [`LINE_MAX`] is held.
    pub fn push(&mut self, data: &[u8]) -> Vec<u8> {
        self.held.extend_from_slice(data);
        if self.held.len() >= LINE_MAX {
            return self.take_all();
        }
        match self.held.iter().rposition(|b| *b == b'\n') {
            Some(i) => {
                let rest = self.held.split_off(i + 1);
                std::mem::replace(&mut self.held, rest)
            }
            None => Vec::new(),
        }
    }

    pub fn pending(&self) -> bool {
        !self.held.is_empty()
    }

    /// Bytes held back (a partial line not in the journal yet).
    pub fn held_len(&self) -> usize {
        self.held.len()
    }

    pub fn take_all(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.held)
    }

    /// Zero what's held (a secret job's buffer, SE23).
    pub fn wipe(&mut self) {
        k2_redact::wipe(&mut self.held);
    }
}

/// When the stall warning goes (ms): 5 min before the stall, or at half
/// the window when that's shorter.
pub fn stall_warn_at(stall_ms: u64) -> u64 {
    stall_ms - (5 * 60 * 1000).min(stall_ms / 2)
}

/// `35m`, `2h05m`, `40s` for log lines.
fn human_secs(s: u64) -> String {
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        _ => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// Linux wall, before a job: the dirs it writes get the node's group
/// (`k2job` runs with it). A warm target the node filled before the wall
/// is shared once (marker); the code checkout every time (it's fresh).
/// A job's working folder isn't there when it is about to start (0.46.18).
pub const CWD_MISSING: &str = "cwd_missing";

/// What a [`CWD_MISSING`] job's log and detail say: the folder it asked
/// for (`k2 compute run` sends the folder it ran from, relative to the
/// repo) and the commit it isn't in; else the folder the node made.
pub(crate) fn cwd_missing_detail(rel: Option<&str>, commit: Option<&str>, why: &str) -> String {
    match (rel, commit) {
        (Some(rel), Some(sha)) => format!(
            "the job's working folder {rel} isn't in its checkout at {}: a job starts in the folder {CLI_NAME} compute run ran from (relative to the repo root), so that folder must be in the commit (one with only untracked or ignored files isn't); run it from a folder the commit has ({why})",
            &sha[..sha.len().min(8)],
        ),
        (Some(rel), None) => format!("the job's working folder {rel} doesn't exist: a job with no source starts in its own empty folder ({why})"),
        (None, _) => format!("{why} after the checkout; nothing ran"),
    }
}

fn prepare_for_job_user(target: &Path, caches: &[&Path], src: Option<&Path>) -> Result<(), String> {
    crate::wall::group_dir(target)?;
    let mark = target.join(crate::wall::SHARED_MARK);
    if !mark.exists() {
        crate::wall::share_with_jobs(target)?;
        std::fs::write(&mark, "").map_err(|e| format!("write {}: {e}", mark.display()))?;
    }
    for c in caches {
        crate::wall::group_dir(c)?;
    }
    if let Some(s) = src {
        crate::wall::share_with_jobs(s)?;
    }
    Ok(())
}

/// The first protocol whose servers see `BUN_INSTALL_CACHE_DIR` in a
/// receipt's `env_names` (0.47.6). Fixed, so a later protocol bump never
/// takes it from a 12 server's receipts.
const RECEIPT_BUN_CACHE_PROTOCOL: u32 = 12;

impl Node {
    /// `k2-node run --dev` (dev/smoke only: the node runs as a person and
    /// every job can read that person's files; it claims no wall) may run
    /// another server's job without one, so the queue and per-tenant
    /// bookkeeping are testable without root. It can't get a second server
    /// in life: its offer has no `job-wall`, so `servers.add` refuses
    /// (V59). Every node without `--dev` and without a wall (no
    /// `jobs.toml`, an old setup) refuses tenant jobs.
    fn dev_unwalled(&self) -> bool {
        crate::node::dev_test_exemption(self.opts.dev, &self.layout().config) && matches!(self.wall, Wall::None { .. })
    }

    /// A job's network: the node policy's for the owner; for a tenant the
    /// narrower of the policy's and its share's (V65). On a Mac a tenant's
    /// `no-lan` stays `no-lan` only where its job can get its own egress
    /// proxy (prd-compute-mac-no-lan-v1); else it is `none` (Seatbelt alone
    /// can't close only the LAN).
    pub fn job_network(&self, t: &Tenant) -> Result<Network, (String, String)> {
        let policy = Network::of_policy(&self.local.lock().unwrap().policy.network);
        if t.is_owner() || self.dev_unwalled() {
            return Ok(policy);
        }
        let entry = crate::admin::jobs::tenant_entry(&self.layout().config, t.slot).map_err(|r| (r.code, r.message))?;
        let n = policy.min(entry.network);
        Ok(if cfg!(target_os = "macos") && n == Network::NoLan && self.no_lan_proxy_ready().is_err() { Network::None } else { n })
    }

    /// The job-log line for a job that starts with less than full network
    /// (`None` for full): which setting closed it, and what fails.
    fn job_network_line(&self, t: &Tenant, network: Network) -> Option<String> {
        let policy = Network::of_policy(&self.local.lock().unwrap().policy.network);
        let by_policy = t.is_owner() || self.dev_unwalled() || policy == network;
        let mac_no_lan = cfg!(target_os = "macos") && !by_policy && network == Network::None && policy.min(crate::admin::jobs::tenant_entry(&self.layout().config, t.slot).map(|e| e.network).unwrap_or(Network::None)) == Network::NoLan;
        let mac = if mac_no_lan { MacNoLan::AsNone(self.no_lan_proxy_ready().err().unwrap_or_default()) } else { MacNoLan::No };
        network_line(network, by_policy, &mac)
    }

    /// May a job of `t` start behind this node's wall? Always for the
    /// owner. A tenant needs (V59): a wall at all; on Linux the executor's
    /// tenant wall and a user for its slot; on macOS an `own` server and
    /// its prepared root. `Err((code, detail))`: the job never runs as
    /// another server's user.
    pub async fn tenant_wall_check(&self, t: &Tenant) -> Result<(), (String, String)> {
        if t.is_owner() || self.dev_unwalled() {
            return Ok(());
        }
        let missing = |m: String| (codes::TENANT_WALL_MISSING.to_string(), m);
        let entry = crate::admin::jobs::tenant_entry(&self.layout().config, t.slot).map_err(|r| (r.code, r.message))?;
        match &self.wall {
            Wall::None { why } => Err(missing(format!("this node has no job wall ({why}); it serves only its owner"))),
            Wall::Seatbelt => {
                if entry.trust == Trust::Team {
                    return Err((codes::TEAM_NEEDS_TENANT_WALL.into(), "a Mac node runs jobs only for servers you own (--trust own); per-tenant users for other people's servers aren't built for macOS yet, so use a Linux node for this server".into()));
                }
                if !t.paths.root().is_dir() {
                    return Err(missing(format!("{} isn't prepared (tenant.prepare)", t.paths.root().display())));
                }
                Ok(())
            }
            Wall::JobUser { .. } => match self.job_op(crate::admin::jobs::JobOp::Tenants, vec![], Duration::from_secs(30)).await {
                Ok(crate::admin::jobs::JobAnswer::Tenants(w)) if !w.ready => {
                    let why = w.why.unwrap_or_default();
                    let code = if why.starts_with(codes::TEAM_NEEDS_TENANT_WALL) { codes::TEAM_NEEDS_TENANT_WALL } else { codes::TENANT_WALL_MISSING };
                    Err((code.into(), why))
                }
                Ok(crate::admin::jobs::JobAnswer::Tenants(w)) => match w.users.get(&t.slot.to_string()) {
                    Some(u) if *u == crate::admin::jobs::tenant_user_name(t.slot) && crate::admin::server::user_ids(u).is_some() => Ok(()),
                    Some(u) => Err(missing(format!("{u} isn't a user on this machine (tenant.prepare)"))),
                    None => Err(missing(format!("slot {} has no job user (tenant.prepare)", t.slot))),
                },
                Ok(other) => Err(missing(format!("the executor can't wall tenants (an older k2-node admin?): {other:?}"))),
                Err(e) => Err(missing(format!("the executor can't wall tenants (an older k2-node admin?): {e}"))),
            },
        }
    }

    /// Bytes a tenant's root holds on disk (V74): allocated blocks, never
    /// following a link, bounded (a hostile tree can't make the scan
    /// endless). The owner's home isn't a tenant root (0).
    pub fn tenant_disk_bytes(&self, t: &Tenant) -> u64 {
        if t.is_owner() {
            return 0;
        }
        disk_usage(&t.paths.root())
    }

    /// Is `t` over its share's disk budget (`disk_gb`)? New jobs of an
    /// over-budget tenant wait (`tenant_disk_full`; the queue asks this).
    pub fn tenant_over_disk(&self, t: &Tenant) -> bool {
        self.tenant_over_disk_with(t, |gb| u64::from(gb) << 30)
    }

    pub(super) fn tenant_over_disk_with(&self, t: &Tenant, budget: impl Fn(u32) -> u64) -> bool {
        if t.is_owner() {
            return false;
        }
        match crate::admin::jobs::tenant_entry(&self.layout().config, t.slot) {
            Ok(e) => {
                // A walk that hit its caps counts as over (review B F1).
                let (bytes, capped) = disk_usage_walk(&t.paths.root());
                if capped {
                    crate::nlog!("warning: server slot {}'s folder hit the disk walk's cap ({WALK_MAX_DEPTH} levels or {WALK_MAX_ENTRIES} entries, {} counted so far); it counts as over its share", t.slot, super::disk::gib(bytes));
                }
                capped || bytes > budget(e.disk_gb)
            }
            Err(_) => false,
        }
    }

    /// Is the per-tenant wall really on here (offer `tenant-wall` only
    /// then)? Conservative: Linux only (macOS 0.46.3 is one uid, own
    /// servers only: false); the node runs behind the job-user wall; the
    /// executor says the tenant wall is ready, which includes its runtime
    /// self-test (a unit with the tenant sandbox where root's PID 1 is
    /// invisible, `/dev/shm` private and the `no-lan` filter accepted;
    /// systemd ≥ 247; the user/ACL tools); and every approved server
    /// already on this node has its own user. One local socket round
    /// trip (the self-test runs once per executor process).
    pub async fn tenant_wall_on(&self) -> bool {
        if !cfg!(target_os = "linux") || !matches!(self.wall, Wall::JobUser { .. }) {
            return false;
        }
        let w = match self.job_op(crate::admin::jobs::JobOp::Tenants, vec![], Duration::from_secs(60)).await {
            Ok(crate::admin::jobs::JobAnswer::Tenants(w)) if w.ready => w,
            _ => return false,
        };
        for t in self.tenants() {
            if t.is_owner() {
                continue;
            }
            let approved = crate::admin::jobs::tenant_entry(&self.layout().config, t.slot).is_ok_and(|e| e.may_attach(self.now()));
            if !approved {
                continue;
            }
            let want = crate::admin::jobs::tenant_user_name(t.slot);
            if w.users.get(&t.slot.to_string()) != Some(&want) || crate::admin::server::user_ids(&want).is_none() {
                return false;
            }
        }
        true
    }

    /// One pass of the tenant wall watch: for every other server, hold
    /// its queued jobs (`fairq.set_blocked`) while its wall isn't there
    /// (`tenant_wall_missing`, `team_needs_tenant_wall`: no job wall, no
    /// user, an older executor, an unprepared root) or its root is over
    /// its disk budget (`tenant_disk_full`); clear the hold once it is.
    /// Then the `team` disk scan stops running jobs over budget (V74).
    /// Returns the holds set, by slot.
    pub async fn tenant_wall_pass(self: &Arc<Self>) -> std::collections::BTreeMap<k2_node_proto::share::Slot, String> {
        let mut held = std::collections::BTreeMap::new();
        for t in self.tenants() {
            if t.is_owner() {
                continue;
            }
            // Measured (and over its share, its own cold data evicted)
            // before anything is held or stopped.
            let over = self.tenant_share_pass(&t, |gb| u64::from(gb) << 30).await;
            let why = match self.tenant_wall_check(&t).await {
                Err((code, _)) => Some(code),
                Ok(()) if over => Some(codes::TENANT_DISK_FULL.to_string()),
                Ok(()) => None,
            };
            if let Some(w) = &why {
                held.insert(t.slot, w.clone());
            }
            self.fairq.set_blocked(t.slot, why);
        }
        for (slot, job) in self.team_disk_scan() {
            crate::nlog!("slot {slot} job {job}: stopped, its server is over its disk budget");
        }
        held
    }

    /// Run [`Self::tenant_wall_pass`] now and every `every` (60 s in life;
    /// the node's background start calls this once).
    pub fn spawn_tenant_wall_watch(self: &Arc<Self>, every: Duration) {
        let node = self.clone();
        tokio::spawn(async move {
            loop {
                node.tenant_wall_pass().await;
                tokio::time::sleep(every).await;
            }
        });
    }

    /// The 60 s `team` scan (V74): every `team` tenant over its disk
    /// budget has its running jobs stopped as a **result** (`failed /
    /// tenant_disk_full`, not infra, so it isn't retried into the same
    /// full disk). Returns the stopped `(slot, job_id)`s. The node ticker
    /// calls it.
    pub fn team_disk_scan(&self) -> Vec<(k2_node_proto::share::Slot, String)> {
        self.team_disk_scan_with(|gb| u64::from(gb) << 30)
    }

    fn team_disk_scan_with(&self, budget: impl Fn(u32) -> u64) -> Vec<(k2_node_proto::share::Slot, String)> {
        let mut stopped = Vec::new();
        for t in self.tenants() {
            let Ok(e) = crate::admin::jobs::tenant_entry(&self.layout().config, t.slot) else { continue };
            if t.is_owner() || e.trust != Trust::Team || !self.tenant_over_disk_with(&t, &budget) {
                continue;
            }
            for ((slot, job), j) in self.jobs.lock().unwrap().iter() {
                if *slot == t.slot && j.stop.borrow().is_none() {
                    j.stop.send_replace(Some(StopReason { state: JobState::Failed, reason: codes::TENANT_DISK_FULL.into() }));
                    stopped.push((*slot, job.clone()));
                }
            }
        }
        stopped
    }

    pub(super) async fn unit_status(&self, unit: &str) -> Option<crate::admin::jobs::UnitStatus> {
        match self.job_op(crate::admin::jobs::JobOp::Status { unit: unit.to_string() }, vec![], Duration::from_secs(30)).await {
            Ok(crate::admin::jobs::JobAnswer::Status(s)) => Some(s),
            _ => None,
        }
    }

    /// Poll a job unit until its command is over.
    async fn unit_wait_end(&self, unit: &str) -> crate::admin::jobs::UnitStatus {
        loop {
            if let Some(s) = self.unit_status(unit).await {
                if s.ended() {
                    return s;
                }
            }
            tokio::time::sleep(self.opts.unit_poll).await;
        }
    }

    pub(super) async fn run_job(self: Arc<Self>, t: Arc<Tenant>, a: Assign, mut stop: watch::Receiver<Option<StopReason>>) {
        // Protocol 12: a pool job runs in a microVM or not at all (module
        // `vmexec`). Reached only past `may_run` at the assign.
        if a.plan.vm.is_some() {
            return self.run_vm_job(t, a, stop).await;
        }
        let job = a.fence.job_id.clone();
        let gen = a.fence.generation;
        let dirs = JobDirs::new(t.paths.job_dir(&job, gen));
        let unit_mode = matches!(self.wall, Wall::JobUser { .. });
        // V10: a job starting under the wall `none` taints the node key,
        // whatever the reason (`--dev`, an executor that isn't ready,
        // `--no-job-wall`). Before receipt v2's facts are taken, so they
        // name the statement that says so.
        if let Wall::None { why } = &self.wall {
            self.mark_unwalled_start(why);
        }
        // Protocol 9: receipt v2's facts as the job starts (a per-job uid
        // is filled in when the executor gives one).
        if a.plan.receipt_v == Some(k2_node_proto::frames::RECEIPT_V2) {
            let f = self.run_facts(&t, self.base_isolation(&a.plan), None);
            self.set_ci_run(&t, &job, gen, f);
        }
        // A tenant's job runs only behind its own wall (V59): nothing of it
        // is made before that's sure.
        let network = match self.tenant_wall_check(&t).await.and_then(|_| self.job_network(&t)) {
            Ok(n) => n,
            Err((code, detail)) => {
                self.finish_job(&t, &a, None, JobState::Failed, Some(&code), Some(&detail), None, None, None, None, None).await;
                return;
            }
        };
        // 0.46.14: the job's own network ask narrows the node's (`none` is
        // the narrowest there is); a node that can't run it at that network
        // now fails it, never runs it with more.
        let network = match &a.plan.network {
            None => network,
            Some(_) => {
                if let Some((code, detail)) = self.job_network_refusal(&t, &a.plan) {
                    self.finish_job(
                        &t,
                        &a,
                        None,
                        JobState::Failed,
                        Some(code),
                        Some(&detail),
                        None,
                        None,
                        None,
                        None,
                        None,
                    )
                    .await;
                    return;
                }
                network.min(Network::None)
            }
        };
        // 0.46.18: `--userns` only for the node owner's own server, and only
        // where root walls user namespaces (checked again as it starts).
        if let Some((code, detail)) = self.job_userns_refusal(&t, &a.plan) {
            self.finish_job(&t, &a, None, JobState::Failed, Some(code), Some(&detail), None, None, None, None, None).await;
            return;
        }
        // Build statements: the network and isolation it starts under.
        self.set_prov_start(&t, &job, gen, &a.plan, network);
        // A secret job (secret-env, review B-H1) keeps nothing where another
        // workspace's job (same uid on the owner's slot) could read it: its
        // journal is node-only (0600), it gets no warm slot and no shared
        // project cache or sccache server, and its whole tree goes when it
        // ends, before another workspace's job may start.
        let secret_job = !a.plan.secret_env.is_empty();
        // C2: how it shares its uid, as `launch` decided it.
        let uid_share = self.jobs.lock().unwrap().get(&(t.slot, job.clone())).map(|j| j.uid).unwrap_or_default();
        let journal_path = t.paths.journal(&job, gen);
        // H3: a secret job with a uid of its own gets its dirs made closed
        // (no slot-group ACL inherited from `jobs/`, at any depth); the
        // executor hands the tree to that uid before the unit starts.
        let made = if secret_job && unit_mode && uid_share == UidShare::Own { dirs.create_secret(true) } else { dirs.create_for(unit_mode) };
        let mut journal = match made.and_then(|_| JournalWriter::create(&journal_path, a.plan.limits.log_cap_bytes)) {
            Ok(j) => j,
            Err(e) => {
                self.finish_job(&t, &a, None, JobState::Failed, Some("job_dir_failed"), Some(&e), None, None, None, None, None).await;
                return;
            }
        };
        if secret_job {
            use std::os::unix::fs::PermissionsExt;
            if let Err(e) = std::fs::set_permissions(&journal_path, std::fs::Permissions::from_mode(0o600)) {
                let e = format!("journal mode: {e}");
                self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some("job_dir_failed"), Some(&e), None, None, Some(journal), None, None).await;
                return;
            }
        }
        let sys = |j: &mut JournalWriter, msg: &str| {
            let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {msg}\n").as_bytes());
        };

        // A release build (receipt v2, prd-ci-on-compute-for-clients-v1 C6b)
        // builds as a secret job does, with or without secrets: no warm slot,
        // its own CARGO_HOME, sccache and server (`warmth: private`, which the
        // signer requires of every release receipt; PRD §6: nothing another
        // job of the slot left behind reaches it).
        let private_build = secret_job || a.plan.receipt_v.is_some();

        // Sync.
        let mut src_ran: Option<SrcRan> = None;
        let mut lease: Option<Lease> = None;
        // Cache generations (B1): this job's fork, when its plan asks and
        // the node keeps generations; it replaces the warm slot.
        let mut gens_fork: Option<crate::gens::Fork> = None;
        let mut cwd = dirs.root.clone();
        // The main checkout (`src/`, or `src/<src_path>` with `--with`).
        let mut main_checkout = dirs.src.clone();
        if let Some(src) = &a.plan.src {
            // The build's target first, the checkout after (0.47.6): every
            // file of the checkout is then newer than anything a job built
            // into the target it gets (the warm slot is this job's alone
            // from here; a fork's generation was built before the fork).
            // A checkout made first could be older than another job's
            // build that finished into the slot meanwhile, and cargo would
            // keep that build: with one checkout path for every job (the
            // fixed `/work/src`) nothing else tells them apart.
            // Their log lines go after the sync's, where they always were
            // (an older server's job log reads as it did).
            let mut early: Vec<String> = Vec::new();
            let own_uid_secret = secret_job && unit_mode && uid_share == UidShare::Own;
            // `--cold-slot`: no fork (it would hold a generation's build);
            // the job builds on a cleaned warm slot instead.
            let fork = if src.cold_slot { None } else { self.gens_fork(&t, &a, &dirs.root, own_uid_secret).await };
            match fork {
                Some(Ok(f)) => {
                    early.push(f.line());
                    gens_fork = Some(f);
                }
                Some(Err(e)) => early.push(format!("cache generations: no fork ({e}); this job builds as it would without them")),
                None => {}
            }
            let (slot, warmth): (Option<u32>, String) = if gens_fork.is_some() {
                (None, if gens_fork.as_ref().is_some_and(|f| f.from.is_some()) { k2_node_proto::gens::WARMTH_GEN.into() } else { "cold".into() })
            } else if private_build {
                // No warm slot: the build's outputs may hold the value.
                early.push(if secret_job { "target dir: job-private (a secret job never uses a warm slot)" } else { "target dir: job-private (a release build never uses a warm slot)" }.to_string());
                if src.cold_slot {
                    early.push("a clean target (--cold-slot)".to_string());
                }
                (None, "private".into())
            } else {
                // 0.46.20: the folder is this server's and this workspace's (`warm`).
                let fk = t.folder_key(&a.plan.workspace_id, &src.project_key);
                let pc = t.paths.project_cache(&fk);
                let _ = std::fs::create_dir_all(&pc);
                let mut l = self.slots.lock().unwrap().lease(&pc, &fk, src.slots, &src.commit, dirs.private_target.clone());
                // `--cold-slot` (protocol 12): an empty target, cleaned first.
                if src.cold_slot {
                    let line = self.clean_leased_slot(&t, &mut l, &job).await;
                    early.push(line);
                }
                // Never a slot over the warm cap (module `disk`, rule 1).
                for line in self.fit_leased_slot(&t, &mut l, &job, gen, &a.plan.workspace_id).await {
                    early.push(line);
                }
                early.push(format!("target dir: {} ({})", l.slot.map(|n| format!("slot {n}")).unwrap_or_else(|| "job-private".into()), l.warmth));
                let sw = (l.slot, l.warmth.to_string());
                lease = Some(l);
                sw
            };
            match self.sync_src(&t, &a, &dirs, &mut journal, &mut stop).await {
                Ok((ran, main_dir)) => {
                    for line in early {
                        sys(&mut journal, &line);
                    }
                    main_checkout = main_dir.clone();
                    cwd = main_dir;
                    src_ran = Some(SrcRan { slot, warmth: Some(warmth), ..ran });
                }
                Err((code, detail)) => {
                    let stopped = stop.borrow().clone();
                    let (state, reason) = match stopped {
                        Some(s) => (s.state, s.reason),
                        None => (JobState::Failed, code),
                    };
                    sys(&mut journal, &format!("sync failed: {detail}"));
                    self.finish_job(&t, &a, Some(&dirs), state, Some(&reason), Some(&detail), None, None, Some(journal), lease, None).await;
                    return;
                }
            }
        }
        if let Some(rel) = &a.plan.cwd {
            match safe_relative(rel) {
                Some(p) => cwd = cwd.join(p),
                None => {
                    self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some("cwd_invalid"), Some(rel), src_ran, None, Some(journal), lease, None).await;
                    return;
                }
            }
        }
        // 0.46.18 (jobs 9f22e22f, e1f2a581): the job starts only in a folder
        // that is there. A missing one fails it now, with its own reason,
        // not at the spawn as "run bash: No such file or directory".
        if let Err(why) = crate::preflight::cwd_ready(&cwd) {
            let detail = cwd_missing_detail(a.plan.cwd.as_deref(), a.plan.src.as_ref().map(|s| s.commit.as_str()), &why);
            sys(&mut journal, &detail);
            self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(CWD_MISSING), Some(&detail), src_ran, None, Some(journal), lease, None).await;
            return;
        }
        // Protocol 7 (§4.3): what this node is, first in the log.
        if t.speaks_host() {
            let line = self.host.lock().unwrap().line();
            sys(&mut journal, &format!("host: {line}"));
        }
        // The network, cargo's target dir and missing-tool lines (0.46.13)
        // go to a server that speaks easy mode, like the cpus and tools
        // lines: an older one gets its own release's log (golden_solo).
        // A Mac no-lan job's line comes with its proxy, right before it
        // starts (or the line of the `none` it falls back to).
        let mac_no_lan = cfg!(target_os = "macos") && network == Network::NoLan;
        if let Some(n) = &a.plan.network {
            sys(
                &mut journal,
                &asked_network_line(n, cfg!(target_os = "macos")),
            );
        } else if let Some(line) = (t.speaks_easy() && !mac_no_lan)
            .then(|| self.job_network_line(&t, network))
            .flatten()
        {
            sys(&mut journal, &line);
        }
        // Toolchains: explicit needs (required) + what the repo declares
        // (best effort), installed into the node home, cached. The job's
        // packages fall under its server's package policy.
        {
            let mut asked: Vec<String> = a.plan.packages.clone();
            asked.extend(a.plan.needs.iter().filter_map(|n| n.strip_prefix("sys:").map(str::to_string)));
            if !asked.is_empty() {
                self.note_pkg_asked(t.slot, &asked);
            }
        }
        let server = crate::packages::RequestServer { owner: t.is_owner(), fp: t.pin.lock().unwrap().as_ref().map(|p| p.controller_fp.clone()).unwrap_or_default() };
        let resolved = match self.resolve_toolchains(&a, &dirs, &mut journal, &mut stop, server).await {
            Ok(r) => r,
            Err((state, code, detail)) => {
                sys(&mut journal, &format!("toolchains: {detail}"));
                self.finish_job(&t, &a, Some(&dirs), state, Some(&code), Some(&detail), src_ran, None, Some(journal), lease, None).await;
                return;
            }
        };
        let target = match &gens_fork {
            Some(f) => f.target(),
            None => lease.as_ref().map(|l| l.dir.clone()).unwrap_or_else(|| dirs.private_target.clone()),
        };
        let _ = std::fs::create_dir_all(&target);
        // Warm caches by the project key (the controller's hash of its own
        // workspace id and remote; never a name the submitter picks), or
        // the job's own dir when there's no code.
        let cache_dir = match &a.plan.src {
            // A forked job's cargo home and sccache dir are its fork's.
            Some(_) if gens_fork.is_some() => gens_fork.as_ref().map(|f| f.cache_dir()).unwrap_or_else(|| dirs.private_cache()),
            // A secret job's (and a release build's) cargo home and sccache
            // dir are its own.
            Some(_) if private_build => dirs.private_cache(),
            Some(s) => t.paths.project_cache(&t.folder_key(&a.plan.workspace_id, &s.project_key)),
            None => dirs.private_cache(),
        };
        let caches = runner::cache_paths(&cache_dir);
        if a.plan.src.is_some() && !private_build && gens_fork.is_none() {
            // The project's: taken under the eviction lock (module `project_cache`).
            let (n, slot, j, dir) = (self.clone(), t.slot, job.clone(), cache_dir.clone());
            let _ = tokio::task::spawn_blocking(move || n.project_cache_take(slot, &j, gen, &dir)).await;
        } else {
            for d in caches.all() {
                let _ = std::fs::create_dir_all(d);
            }
        }
        // Every job's sccache server is its own (0.47.6; V63): a server keeps
        // the SCCACHE_DIR it started with, so a shared one served one
        // project's cache to another's builds. It shares the project's cache
        // on disk only ([`runner::job_sccache_socket`]).
        let sccache_socket = runner::job_sccache_socket(unit_mode, &dirs);
        // (An older server's job log reads as it did: easy mode's lines only.)
        if t.speaks_easy() && !unit_mode && !runner::sccache_socket_fits(&sccache_socket) {
            sys(&mut journal, &format!("sccache: this job's folder path is too long for a socket ({}); sccache can't start its server here", sccache_socket.display()));
        }
        // 0.47.6: a walled job with code runs in `/work/src` (the executor
        // binds its checkout there), the same path for every job.
        let fixed_src = unit_mode && a.plan.src.is_some() && self.exec_fixed_src.load(Ordering::SeqCst);
        // `--cache NAME` (protocol 6): the workspace's folder that outlives
        // the job. Never for a secret job (it keeps nothing between runs);
        // the server refuses that too. The hold goes back in `finish_job`.
        let mut job_cache_dir: Option<PathBuf> = None;
        if let Some(name) = a.plan.cache.clone() {
            if secret_job {
                let detail = "a job with secret env keeps nothing between runs: no --cache".to_string();
                sys(&mut journal, &detail);
                self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(k2_node_proto::cache::codes::CACHE_WITH_SECRET), Some(&detail), src_ran, None, Some(journal), lease, None).await;
                return;
            }
            let (n, tt, ws) = (self.clone(), t.clone(), a.plan.workspace_id.clone());
            let opened = tokio::task::spawn_blocking(move || n.job_cache_open(&tt, &ws, &name, unit_mode)).await.map_err(|e| e.to_string()).and_then(|r| r);
            match opened {
                Ok((held, notes)) => {
                    for l in notes {
                        sys(&mut journal, &l);
                    }
                    sys(&mut journal, &format!("{}={}", k2_node_proto::cache::ENV_JOB_CACHE, held.dir.display()));
                    job_cache_dir = Some(held.dir.clone());
                    self.job_cache_holds.lock().unwrap().insert((t.slot, job.clone(), gen), held);
                }
                Err(e) => {
                    let detail = format!("cache: {e}");
                    sys(&mut journal, &detail);
                    self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(k2_node_proto::cache::codes::CACHE_FAILED), Some(&detail), src_ran, None, Some(journal), lease, None).await;
                    return;
                }
            }
        }
        if unit_mode {
            // The job (k2job, the node's group) writes these.
            let prep = (target.clone(), caches.clone(), a.plan.src.is_some().then(|| dirs.src.clone()));
            let r = tokio::task::spawn_blocking(move || prepare_for_job_user(&prep.0, &prep.1.all(), prep.2.as_deref())).await;
            if let Ok(Err(e)) | Err(e) = r.map_err(|e| e.to_string()) {
                sys(&mut journal, &format!("preparing the job's folders: {e}"));
            }
        }
        let env = match runner::job_env(&runner::EnvInputs {
            node_home: &self.layout().home,
            job_home: &dirs.home,
            job_tmp: &dirs.tmp,
            target_dir: &target,
            cache_dir: &cache_dir,
            job_id: &job,
            user: &match &self.wall {
                Wall::JobUser { .. } if !t.is_owner() => crate::admin::jobs::tenant_user_name(t.slot),
                Wall::JobUser { user } => user.clone(),
                _ => self.opts.user.clone(),
            },
            extra: &a.plan.env,
            tool_paths: &resolved.path_prepend,
            tool_env: &resolved.env,
            sccache_socket: Some(sccache_socket.as_path()),
            src_dir: a.plan.src.is_some().then_some(main_checkout.as_path()),
            job_cache: job_cache_dir.as_deref(),
        }) {
            Ok(mut e) => {
                // `--with` repos are the node's checkouts too: git may read them.
                for w in &a.plan.with {
                    runner::git_safe_directory(&mut e, &dirs.src.join(&w.path));
                }
                // …and as the unit sees them under the fixed mount.
                if fixed_src {
                    for p in std::iter::once(main_checkout.clone()).chain(a.plan.with.iter().map(|w| dirs.src.join(&w.path))) {
                        runner::git_safe_directory_in_unit(&mut e, &runner::unit_path(&p, &dirs.src));
                    }
                }
                e
            }
            Err((code, name)) => {
                self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some("env_refused"), Some(&format!("{code}: {name}")), src_ran, None, Some(journal), lease, None).await;
                return;
            }
        };
        // Git access (protocol 8, GH#78): the plan's granted repos through
        // git's own credential helper, a socket in the job's root. The token
        // is never in the env (only the helper's address is), so this job
        // keeps its warm slot, sccache and `--cache` (unlike `--secret`).
        let env = if a.plan.git_access.is_empty() {
            env
        } else {
            let mut env = env;
            let late: crate::journal::LateRedactor = Default::default();
            journal.set_late_redactor(late.clone());
            let repos: Vec<String> = a.plan.git_access.iter().filter_map(|r| k2_node_proto::gitcred::owner_repo(r).map(|(o, n)| format!("{o}/{n}"))).collect();
            match self.git_helper_for(&t, &a, &dirs.root, unit_mode, late) {
                Ok(cfg) if runner::git_config_append(&mut env, &cfg) => {
                    sys(&mut journal, &format!("git access: {} (read-only, short-lived tokens through git's credential helper; plain git clone/fetch of https://github.com/<repo> works)", repos.join(", ")));
                }
                Ok(_) => {
                    self.git_helper_drop(&t, &job, gen);
                    sys(&mut journal, "git access inside the job: off (its own GIT_CONFIG_COUNT isn't a number)");
                }
                Err(why) => sys(&mut journal, &format!("git access inside the job: off ({why}); the node's own fetch of the source still uses it ({})", repos.join(", "))),
            }
            env
        };
        // The easy-mode job work (protocol 6) only for a server that speaks it:
        // an older one gets its own release's job, frames and log.
        let easy = t.speaks_easy();
        // CE-15 + its own loopback ports.
        let job_cpus = self.job_cpus(&t, &a);
        // R2: `--cpus N+M` (protocol 10 only).
        let cpu_plan = self.cpu_plan(&t, &a, unit_mode);
        let port_block = self.jobs.lock().unwrap().get(&(t.slot, job.clone())).and_then(|j| j.port_block);
        let env = if easy { with_job_hints(env, &a.plan.env, job_cpus, cpu_plan.max_cpus, port_block) } else { env };
        // Protocol 7 (§4.5): K2_NODE_OS / _DISTRO / _DISTRO_VERSION / _PKG.
        let env = if t.speaks_host() { with_host_env(env, &self.host.lock().unwrap()) } else { env };
        if easy {
            let ports = port_block.map(|b| {
                let base = k2_node_proto::env::JOB_PORT_FIRST + b * k2_node_proto::env::JOB_PORT_BLOCK;
                format!("; ports {base}-{} (K2_JOB_PORT_BASE, K2_JOB_PORT_COUNT)", base + k2_node_proto::env::JOB_PORT_BLOCK - 1)
            });
            sys(&mut journal, &format!("cpus: {job_cpus} (K2_JOB_CPUS; the test thread counts unless its env sets them){}", ports.unwrap_or_default()));
            if let Some(line) = super::cpu::burst_line(&a.plan, &cpu_plan) {
                sys(&mut journal, &line);
            }
        }
        // CE-4: what the job's PATH really resolves to, before it starts.
        let mut tools_used = std::collections::BTreeMap::new();
        let explicit_needs = k2_node_proto::needs::parse_all(&a.plan.needs).unwrap_or_default();
        if easy {
            tools_used = crate::toolchain::tools_used(&env, &cwd, &explicit_needs).await;
            sys(&mut journal, &crate::toolchain::tools_line(&tools_used));
        }
        if easy {
            // A tool the command calls that the job's PATH lacks: say which
            // --needs brings it, before the command fails with "not found".
            for hint in crate::toolchain::missing_tool_hints(&a.plan.argv, &env, &explicit_needs) {
                sys(&mut journal, &hint);
            }
            // Where cargo builds: the slot's target dir, not ./target.
            sys(&mut journal, &runner::target_dir_line(&env, &target));
        }
        if stop.borrow().is_some() {
            let s = stop.borrow().clone().unwrap_or(StopReason { state: JobState::Cancelled, reason: "cancelled".into() });
            self.finish_job(&t, &a, Some(&dirs), s.state, Some(&s.reason), None, src_ran, None, Some(journal), lease, None).await;
            return;
        }

        // Secret-env (SE18–SE20): right before spawn, the job's secret env,
        // sealed to a one-time key; held in memory only, until the spawn.
        // A secret job always takes the pipe path below (SE25: no spool
        // file, no adoption across a k2-node restart; a restart interrupts
        // it and the retry asks again).
        let mut secrets: Option<k2_node_proto::secret::Plain> = None;
        let mut redactor: Option<Arc<k2_redact::Redactor>> = None;
        if !a.plan.secret_env.is_empty() {
            // Every rule again right before the ask (a lane or a share may
            // have changed since assign; C3b, V24).
            let refused = self.secret_env_refusal(&t).map(|(c, d)| (c, d.to_string())).or_else(|| self.secret_plan_refusal(&t, &a.plan, uid_share));
            if let Some((code, detail)) = refused {
                sys(&mut journal, &format!("secret env: {code}: {detail}"));
                self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some(code), Some(&detail), src_ran, None, Some(journal), lease, None).await;
                return;
            }
            match self.pull_secrets(&t, &a, unit_mode, &env, &mut stop).await {
                Ok(p) => {
                    let (r, short) = job_redactor(&p);
                    journal.set_redactor(r.clone());
                    for n in short {
                        sys(&mut journal, &format!("secret env {n}: its value is under {} bytes, so it isn't redacted from the logs", k2_redact::SURFACE_MIN_LEN));
                    }
                    sys(&mut journal, &format!("secret env: {} (from the server's vault, sealed to this attempt)", p.names().join(", ")));
                    redactor = Some(r);
                    secrets = Some(p);
                }
                Err((state, code, detail)) => {
                    sys(&mut journal, &format!("secret env: {code}: {detail}"));
                    self.finish_job(&t, &a, Some(&dirs), state, Some(&code), Some(&detail), src_ran, None, Some(journal), lease, None).await;
                    return;
                }
            }
        }

        // Smoke lock + spawn, behind the wall.
        // While an iPhone runs, a job with no --mem gets the cap minus its
        // reservation, not the whole cap (IR-8).
        let mem_limit = a.plan.limits.mem_bytes.unwrap_or_else(|| self.sim.default_job_mem(self.local.lock().unwrap().policy.mem_cap_bytes));
        self.take_smoke_lock(&job);
        let key = t.job_key(&job, gen);
        // Update continuity (prd-compute-update-continuity-v1 §5.1–§5.3):
        // stdout/stderr go to spool files and the run facts go in the
        // ledger before the spawn, so a later k2-node process finds this job
        // again and adopts it. Behind the Linux wall the job's unit holds it;
        // elsewhere a `job-hold` process does. A secret-env job keeps its
        // pipes and is never adopted (SE25): a restart interrupts it and the
        // retry asks for its secrets again.
        let holder_bin = if unit_mode { None } else { self.opts.job_holder.clone() };
        let spooled = !secret_job && (unit_mode || holder_bin.is_some());
        let spools = if spooled {
            let dir = self.spool_dir(&t, &dirs);
            match spool::create(&dir, &key, "out").and_then(|o| spool::create(&dir, &key, "err").map(|e| (o, e))) {
                Ok(s) => Some(s),
                Err(e) => {
                    sys(&mut journal, &format!("output files: {e}"));
                    self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some("spawn_failed"), Some(&e), src_ran, None, Some(journal), lease, None).await;
                    return;
                }
            }
        } else {
            None
        };
        let deadline_unix = self.now().saturating_add(a.plan.limits.max_secs.max(1) as i64);
        let hold_dir = self.hold_dir(&t, &key);
        let mut facts = spools.as_ref().map(|(o, e)| RunFacts {
            v: RUN_V,
            kind: RunKind::Provisional,
            node_version: super::NODE_VERSION.to_string(),
            unit: if unit_mode { crate::admin::jobs::unit_name(&key) } else { None },
            hold_dir: (!unit_mode).then(|| hold_dir.clone()),
            holder: None,
            out: Some(o.facts.clone()),
            err: Some(e.facts.clone()),
            cwd: cwd.clone(),
            target: target.clone(),
            lease: lease.as_ref().map(LeaseFacts::of),
            mem_limit,
            deadline: deadline_unix,
            smoke: self.smoke.lock().unwrap().owned(),
            port_block,
            job_cache: self.job_cache_holds.lock().unwrap().get(&(t.slot, job.clone(), gen)).map(HeldFacts::of),
            easy,
            tools_used: tools_used.clone(),
            log_dropped: 0,
            rust: self.jobs.lock().unwrap().get(&(t.slot, job.clone())).map(|j| j.rust.clone()).unwrap_or_default(),
            ci_run: self.ci_run(&t, &job, gen),
            egress: None,
            rc_file: None,
        });
        // C18: the provisional facts are on disk before anything starts, so
        // a crash between the spawn and `set_running` still leaves what the
        // next process needs to find and stop it.
        if let Some(f) = &facts {
            self.save_run(&t, &job, gen, f);
        }
        let (writers, readers) = match spools {
            Some((o, e)) => (Some((o.writer, e.writer)), Some((o.reader, e.reader))),
            None => (None, None),
        };
        // GPU jobs S2: `--exclusive --gpu` (a benchmark, a timing test) waits
        // up to 5 min for a quiet host first: load under 0.25 × CPUs and its
        // GPU under 5% busy. Then it starts anyway, saying why (never a hang).
        if a.plan.exclusive && a.plan.gpu.is_some() && unit_mode {
            let pcis: Vec<String> = self.ready_gpus_for(&t).into_iter().map(|g| g.pci).collect();
            sys(&mut journal, &format!("--exclusive --gpu: waiting up to {} for a quiet host (load under 0.25 × CPUs, the GPU under 5% busy)", human_secs(self.opts.quiet_wait.as_secs())));
            let w = crate::jobstat::wait_quiet(
                move || {
                    let sysfs = std::path::Path::new(crate::gpu::SYS);
                    (crate::jobstat::load1_milli(), pcis.iter().filter_map(|p| crate::jobstat::gpu_busy_pct(sysfs, p)).collect())
                },
                self.facts.cores as u32,
                self.opts.quiet_wait,
                self.opts.quiet_poll,
            )
            .await;
            match w.not_quiet {
                None => sys(&mut journal, &format!("host quiet after {}", human_secs(w.waited.as_secs()))),
                Some(why) => sys(&mut journal, &format!("host not quiet after {} ({why}); starting anyway", human_secs(w.waited.as_secs()))),
            }
        }
        // CE-19: the host at the start, read right before the spawn, so the
        // job's env says what its "host at start" line says (one reading):
        // K2_QUIET_HOST=yes|no, and K2_QUIET_HOST_WHY when no. The steal
        // window runs after the spawn, off the job's path. A GPU job's GPU
        // isn't leased yet: the busiest of the ones it may get.
        let host_start = easy.then(|| {
            let gpu_pcis = if a.plan.gpu.is_some() { self.ready_gpus_for(&t).into_iter().map(|g| g.pci).collect() } else { Vec::new() };
            let extra = crate::jobstat::HostExtra { foreign_lock: self.local.lock().unwrap().locks.holding.is_some(), gpu_pcis };
            let others = self.jobs.lock().unwrap().len().saturating_sub(1) as u32;
            crate::jobstat::host_now(self.now(), self.facts.cores as u32, others, &extra)
        });
        let env = match &host_start {
            Some(h) => with_quiet_env(env, h),
            None => env,
        };
        // prd-compute-mac-no-lan-v1 §5.2–§5.4: a Mac no-lan job reaches the
        // internet only through its own egress proxy on loopback. No proxy
        // (the owner's switch, or it couldn't start): `none`, never `on`.
        let (env, network, egress) = if mac_no_lan {
            let proxy = match self.no_lan_proxy_ready() {
                Ok(bin) => {
                    let dir = self.egress_dir(&t, &key);
                    self.egress_start(bin, dir, &key, port_block, deadline_unix.saturating_add(crate::hold::DEADLINE_SLACK_SECS)).await.map_err(MacNoLan::ProxyFailed)
                }
                Err(why) => Err(MacNoLan::AsNone(why)),
            };
            match proxy {
                Ok(r) => {
                    let (env, replaced) = super::egress_run::with_proxy_env(env, &a.plan.env, r.port());
                    if easy {
                        if let Some(line) = network_line(Network::NoLan, true, &MacNoLan::Proxy(r.port())) {
                            sys(&mut journal, &line);
                        }
                        if let Some(line) = super::egress_run::replaced_line(&replaced) {
                            sys(&mut journal, &line);
                        }
                    }
                    // On disk before the job starts: a crash from here on
                    // still leaves what stops the proxy (`stop_named`).
                    if let Some(f) = facts.as_mut() {
                        f.egress = Some(r.clone());
                        self.save_run(&t, &job, gen, f);
                    }
                    (env, Network::NoLan, Some(r))
                }
                Err(mac) => {
                    crate::nlog!("job {job} gen {gen}: no-lan runs as none: {mac:?}");
                    self.set_prov_start(&t, &job, gen, &a.plan, Network::None);
                    if let Some(line) = easy.then(|| network_line(Network::None, false, &mac)).flatten() {
                        sys(&mut journal, &line);
                    }
                    (env, Network::None, None)
                }
            }
        } else {
            (env, network, None)
        };
        // 0.46.17: a proxy in the job's env never takes loopback.
        let (env, no_proxy_set) = super::egress_run::with_loopback_no_proxy(env);
        if no_proxy_set && easy {
            sys(&mut journal, "network: your proxy env skips loopback (NO_PROXY and no_proxy name localhost,127.0.0.1,::1)");
        }
        let proxy_port = egress.as_ref().map(|r| r.port());
        // GPU jobs (0.46.11): only a walled unit gets a GPU (root leases the
        // device); never a GPU job run anywhere else without one.
        // 0.46.18: its folder once more, right before the start (it was
        // checked after the checkout; the toolchains may have taken a while).
        let started = if let Err(why) = crate::preflight::cwd_ready(&cwd) {
            Err(format!("{why}: it was there after the checkout and went before the job could start; nothing ran"))
        } else if a.plan.gpu.is_some() && !unit_mode {
            Err(format!("{}: this node can't give a job a GPU here (GPU jobs need the Linux job wall)", k2_node_proto::gpu::codes::GPU_UNAVAILABLE))
        } else if unit_mode {
            let mut rw = vec![target.clone()];
            rw.extend(caches.all().map(Path::to_path_buf));
            // The job cache (under the slot's `cache/`, which the executor
            // allows as a read-write path).
            if let Some(c) = &job_cache_dir {
                rw.push(c.clone());
            }
            self.start_unit(&t, &a, &dirs, &cwd, fixed_src, &env, rw, network, mem_limit, secrets.as_ref(), writers, readers.as_ref().map(|(_, e)| e), uid_share == UidShare::Own).await
        } else if let (Some(bin), Some((out_w, err_w))) = (holder_bin.as_ref(), writers) {
            self.start_held(&t, &a, &cwd, &env, network, proxy_port, bin, &hold_dir, out_w, err_w, deadline_unix).await.map(|p| (p, None, None, None, None))
        } else {
            self.start_local(&t, &a, &cwd, &env, network, proxy_port).map(|(p, o, e)| (p, o, e, None, None))
        };
        // SE19: the plaintext goes as soon as the unit has it (the
        // redactor's copy stays until the job ends).
        drop(secrets.take());
        let (proc, out_pipe, err_pipe, uid_index, gpu) = match started {
            Ok(s) => s,
            Err(e) => {
                sys(&mut journal, &e);
                if let Some(r) = &egress {
                    self.egress_release(r);
                }
                self.finish_job(&t, &a, Some(&dirs), JobState::Failed, Some("spawn_failed"), Some(&e), src_ran, None, Some(journal), lease, None).await;
                return;
            }
        };
        // The proxy ends with the job's process group.
        if let Some(r) = &egress {
            self.egress_job_started(r, proc.pgid());
        }
        // GPU jobs: which GPU root leased to it.
        if let Some(pci) = &gpu {
            sys(&mut journal, &format!("GPU: {pci} ($K2_GPU_RENDER is its render node; no other job holds it)"));
        }
        // C2: its own uid, from the slot's pool: the receipt says so.
        if let Some(i) = uid_index {
            sys(&mut journal, &format!("runs as a uid of its own ({}, pool index {i}); no other job shares it", crate::admin::jobpool::pool_user_name(t.slot, i)));
            self.set_ci_run_job_uid(&t, &job, gen, i);
            self.set_prov_start_job_uid(&t, &job, gen);
        } else if uid_share == UidShare::SlotAlone {
            sys(&mut journal, "runs as this server's job user with no other job beside it (no per-job uid on this node)");
        }
        let pgid = proc.pgid();
        {
            let l = t.ledger.lock().unwrap();
            let _ = l.set_running(&job, gen, pgid.max(0) as u32, src_ran.as_ref(), self.now());
        }
        if let Some(f) = facts.as_mut() {
            match &proc {
                Proc::Unit { unit, rc, .. } => {
                    f.kind = RunKind::Unit;
                    f.unit = Some(unit.clone());
                    f.rc_file = rc.clone();
                }
                Proc::Holder { facts: h, .. } => {
                    f.kind = RunKind::Holder;
                    f.holder = Some(h.clone());
                }
                Proc::Local { .. } => {}
            }
            self.save_run(&t, &job, gen, f);
            self.set_adoptable(t.slot, &job, gen);
        }
        t.ship.notify_one();
        let mut outs: Vec<(OutSrc, k2_node_proto::frames::LogStream)> = Vec::new();
        if let Some((o, e)) = readers {
            outs.push((OutSrc::Spool(spool::Tail::new(o, 0)), k2_node_proto::frames::LogStream::Out));
            outs.push((OutSrc::Spool(spool::Tail::new(e, 0)), k2_node_proto::frames::LogStream::Err));
        }
        if let Some(p) = out_pipe {
            outs.push((OutSrc::Pipe(p), k2_node_proto::frames::LogStream::Out));
        }
        if let Some(p) = err_pipe {
            outs.push((OutSrc::Pipe(p), k2_node_proto::frames::LogStream::Err));
        }
        let live = Live {
            dirs,
            cwd,
            target,
            src_ran,
            lease,
            proc,
            outs,
            journal,
            redactor,
            mem_limit,
            easy,
            tools_used,
            deadline: std::time::Instant::now() + Duration::from_secs(a.plan.limits.max_secs.max(1)),
            facts: facts.map(|f| Arc::new(Mutex::new(f))),
            preset: None,
            preset_detail: None,
            adopted: false,
            gpu,
            host_start,
            egress,
        };
        // An update's drain waits for this (the status file's running_until).
        self.job_ends_by(t.slot, &job, self.now().saturating_add(a.plan.limits.max_secs.max(1) as i64));
        self.supervise(t, a, live, stop).await;
    }

    /// One job's life after its spawn (fresh, or adopted from an earlier
    /// k2-node process, §5.6): the output, the wait (exit, stop, timeout,
    /// stall, memory), a detach for an update, the artifacts and the end.
    pub(super) async fn supervise(self: Arc<Self>, t: Arc<Tenant>, a: Assign, live: Live, mut stop: watch::Receiver<Option<StopReason>>) {
        let Live { dirs, cwd, target, src_ran, lease, mut proc, outs, journal, redactor, mem_limit, easy, tools_used, deadline, facts, preset, preset_detail, adopted, gpu, host_start, egress } = live;
        // GPU jobs S2: what the end stamp looks at beyond load and jobs.
        let host_extra = || crate::jobstat::HostExtra { foreign_lock: self.local.lock().unwrap().locks.holding.is_some(), gpu_pcis: gpu.iter().cloned().collect() };
        let job = a.fence.job_id.clone();
        let gen = a.fence.generation;
        if let Proc::Unit { unit, cg, .. } = &mut proc {
            *cg = self.unit_status(unit).await.and_then(|s| s.control_group).map(|c| PathBuf::from("/sys/fs/cgroup").join(c.trim_start_matches('/')));
        }
        let mut usage = crate::jobstat::ResWatch::new(proc.usage_source());
        self.stuck_track.note_source(t.slot, &job, gen, usage.source.clone());
        let watch_usage = usage.source != crate::jobstat::Source::None;
        // GPU jobs S4: the job's GPU, read with the usage tick (the whole
        // device: memory counts from what it held as the job started).
        let gpu_sys = std::path::Path::new(crate::gpu::SYS);
        let mut gpu_watch = gpu.as_deref().map(|pci| crate::jobstat::GpuWatch::new(pci, crate::jobstat::read_gpu(gpu_sys, pci)));
        // GPU jobs S6: the job's own GPU memory against its budget
        // (`--gpu-mem`, or the default on a unified GPU), read by root
        // from the DRM fdinfo of its unit's processes on the usage tick.
        let gpu_unit = match &proc {
            Proc::Unit { unit, .. } if a.plan.gpu.is_some() => Some(unit.clone()),
            _ => None,
        };
        let mut gpu_mem_watch = gpu_unit.as_ref().and_then(|_| self.gpu_mem_cap(&a.plan)).map(crate::jobstat::GpuMemWatch::new);
        let mut gpu_mem_detail: Option<String> = None;

        // Output into the journal: pipes are pumped, spool files tailed.
        // `last_out` = ms after `t0` of the last stdout/stderr bytes (the
        // stall watch reads it).
        let journal = Arc::new(Mutex::new(journal));
        if let Some(w) = gpu_mem_watch.as_ref().filter(|_| easy && !adopted) {
            let line = if self.gpu_usage_ready() {
                format!("[k2-node] GPU memory: this job's own is watched against its --gpu-mem {} (stopped above it by more than {}%)\n", crate::jobstat::gib(w.cap), k2_node_proto::gpu::GPU_MEM_SLACK_PCT)
            } else {
                format!("[k2-node] GPU memory: not watched on this node (its root executor is older than k2-node 0.46.11); on an APU it comes out of system RAM beside --mem, so leave {} for it\n", crate::jobstat::gib(w.cap))
            };
            let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, line.as_bytes());
        }
        // Git access: the credential helper's lines go into the shared journal.
        self.git_helper_attach(&t, &job, gen, &journal);
        let t0 = std::time::Instant::now();
        let last_out = Arc::new(AtomicU64::new(0));
        let (tail_tx, tail_rx) = watch::channel(TailCmd::Run);
        let mut pumps = Vec::new();
        let mut tailers = Vec::new();
        for (src, stream) in outs {
            match src {
                OutSrc::Pipe(pipe) => pumps.push(spawn_pipe_pump(pipe, stream, journal.clone(), t.clone(), last_out.clone(), t0, redactor.clone())),
                OutSrc::Spool(tail) => tailers.push(self.spawn_tailer(TailCtx {
                    t: t.clone(),
                    journal: journal.clone(),
                    last: last_out.clone(),
                    t0,
                    stream,
                    facts: facts.clone(),
                    cmd: tail_rx.clone(),
                    job: job.clone(),
                    gen,
                    tail,
                })),
            }
        }
        // A Mac no-lan job's proxy: its refusals into the log as they happen.
        let egress_keep = egress.clone();
        let egress_watch = egress.map(|r| self.spawn_egress_watch(r, journal.clone(), t.clone(), facts.clone(), job.clone(), gen, tail_rx.clone()));

        // CE-19: the host at the start was read before the spawn (the job's
        // K2_QUIET_HOST); the steal window runs here, off the job's path,
        // and the line lands in the log when it's done. An adopted job
        // started long ago: no start stamp.
        let host_start = host_start.filter(|_| easy && !adopted).map(|h| {
            let j = journal.clone();
            tokio::spawn(async move {
                let steal = tokio::task::spawn_blocking(|| crate::jobstat::steal_permille(Duration::from_secs(1))).await.ok()?;
                let h = k2_node_proto::results::HostSample { steal_permille: steal, ..h };
                let _ = j.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {}\n", crate::jobstat::host_line("start", &h)).as_bytes());
                Some(h)
            })
        });

        // Wait: exit, stop, timeout, memory.
        let deadline = tokio::time::Instant::from_std(deadline);
        // Only a plain process without a cgroup leaf needs the RSS cap
        // (macOS); a leaf or a job unit has a hard `memory.max`. It ends
        // the job only after readings in a row over it (memwatch), never
        // on one.
        let mut mem_cap = proc.needs_rss_sampler().then(|| crate::memwatch::MemCapWatch::new(mem_limit));
        // Stall watch: no output for `stall_secs` and (D4, `stall-cpu`)
        // under 1% of one CPU as long ends the job (a hung test shouldn't
        // hold the slot until the wall clock; a silent fuzzer that works
        // keeps running).
        let stall_ms = a.plan.stall_secs.filter(|s| *s > 0).map(|s| s.saturating_mul(1000));
        // The disk guard's warning near the budget (disk.rs): this runner
        // is its journal's one writer, so it takes the line itself.
        let mut disk_note_tick = tokio::time::interval(super::disk::DISK_NOTE_TICK);
        disk_note_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut stall_tick = tokio::time::interval(Duration::from_millis(stall_ms.map(|m| (m / 4).clamp(50, 1000)).unwrap_or(1000)));
        stall_tick.tick().await;
        // The usage tick (CE-14, the stall rule's CPU, the macOS cap):
        // every `rss_every`, or a quarter of the stall window when shorter.
        let usage_every = stall_ms.map_or(self.opts.rss_every, |m| self.opts.rss_every.min(Duration::from_millis((m / 4).max(50))));
        let mut usage_tick = tokio::time::interval(usage_every);
        if easy && stall_ms.is_some() && !watch_usage {
            let _ = journal.lock().unwrap().append(
                k2_node_proto::frames::LogStream::Sys,
                b"[k2-node] stall watch for this job: silence alone ends it (this node can't read this job's CPU; its root executor may be older than k2-node)\n",
            );
        }
        let mut next_busy_note_ms = 0u64;
        // CE-10: one log line before a stall ends the job (at stall − 5 min,
        // or half the window when that's shorter), again only after it
        // printed or worked in between.
        let mut stall_warned = false;
        let mut stall_alert = super::stall_alert::PendingStallAlert::default();
        // Which stall rule ended it (the job's detail names it) and the
        // job's CPU then.
        let mut stall_end: Option<(k2_node_proto::stall::StallRule, u64)> = None;
        // An adopted job that ended while no node watched (or whose holder
        // is gone) has nothing to wait for.
        let mut ended_by: Option<StopReason> = preset.clone();
        let mut status = None;
        let mut detach = false;
        while preset.is_none() {
            tokio::select! {
                s = self.proc_wait(&mut proc) => { status = s; break; }
                r = stop.changed() => {
                    if r.is_ok() {
                        if let Some(s) = stop.borrow().clone() {
                            if s.reason == DETACH {
                                detach = true;
                            } else {
                                ended_by = Some(s);
                            }
                            break;
                        }
                    }
                }
                _ = tokio::time::sleep_until(deadline) => {
                    ended_by = Some(StopReason { state: JobState::Timeout, reason: "timeout".into() });
                    break;
                }
                _ = disk_note_tick.tick() => {
                    if let Some(w) = self.take_disk_warning(t.slot, &job, gen) {
                        let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {w}\n").as_bytes());
                        t.ship.notify_one();
                    }
                }
                _ = stall_tick.tick(), if stall_ms.is_some() => {
                    let now_ms = t0.elapsed().as_millis() as u64;
                    let quiet = now_ms.saturating_sub(last_out.load(Ordering::Relaxed));
                    let m = stall_ms.unwrap_or(u64::MAX);
                    // An older server's job keeps the output-only rule.
                    if if easy { usage.stalled(quiet, now_ms, m) } else { quiet >= m } {
                        use k2_node_proto::stall::StallRule;
                        let rule = if !easy {
                            StallRule::NoOutput
                        } else if usage.cpu_known {
                            StallRule::NoOutputNoCpu
                        } else {
                            StallRule::CpuUnreadable
                        };
                        stall_end = Some((rule, usage.last_rate_permille));
                        ended_by = Some(StopReason { state: JobState::Timeout, reason: "stalled".into() });
                        break;
                    }
                    let warn_at = stall_warn_at(m);
                    let idle = if usage.cpu_known { now_ms.saturating_sub(usage.last_busy_ms) } else { quiet };
                    if !easy || quiet < warn_at || idle < warn_at {
                        stall_warned = false;
                        stall_alert.reset();
                    } else {
                        if !stall_warned {
                            stall_warned = true;
                            let line = super::stall_alert::log_line(&human_secs(quiet.min(idle) / 1000), &human_secs(m / 1000), usage.cpu_known);
                            let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, line.as_bytes());
                            t.ship.notify_one();
                            stall_alert.arm();
                        }
                        // To the server while it is owed (0.47.6, `stall-alert`).
                        stall_alert.flush(&t.hub, || super::stall_alert::warning(&job, gen, quiet, idle, m, usage.cpu_known));
                    }
                    if !easy || quiet < m {
                        next_busy_note_ms = 0;
                    } else if now_ms >= next_busy_note_ms {
                        // Silent but working (D4): it keeps running; say so
                        // now and every 30 min.
                        let line = format!(
                            "[k2-node] quiet but busy: no output for {}, but the job is using CPU ({}.{}% of one CPU just now); a silent job is stopped only when it is also idle\n",
                            human_secs(quiet / 1000),
                            usage.last_rate_permille / 10,
                            usage.last_rate_permille % 10
                        );
                        let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, line.as_bytes());
                        t.ship.notify_one();
                        next_busy_note_ms = now_ms.saturating_add(k2_node_proto::frames::QUIET_BUSY_NOTE_SECS * 1000);
                    }
                }
                _ = usage_tick.tick(), if watch_usage || mem_cap.is_some() || gpu_watch.is_some() || gpu_mem_watch.is_some() => {
                    if let (Some(w), Some(unit)) = (gpu_mem_watch.as_mut(), gpu_unit.as_deref()) {
                        if let Some(r) = self.gpu_mem_sample(unit).await {
                            if let Some(d) = w.fold(&r) {
                                gpu_mem_detail = Some(d);
                                ended_by = Some(StopReason { state: JobState::Failed, reason: k2_node_proto::gpu::codes::GPU_MEM_CAP.into() });
                                break;
                            }
                        }
                    }
                    if let Some(g) = gpu_watch.as_mut() {
                        let pci = g.pci.clone();
                        if let Ok(r) = tokio::task::spawn_blocking(move || crate::jobstat::read_gpu(std::path::Path::new(crate::gpu::SYS), &pci)).await {
                            g.fold(&r);
                        }
                    }
                    let (src, sampler) = (usage.source.clone(), self.opts.rss.clone());
                    let r = tokio::task::spawn_blocking(move || crate::jobstat::read_usage(&src, sampler.as_ref())).await.ok();
                    let at_ms = t0.elapsed().as_millis() as u64;
                    let now = r.and_then(|r| usage.fold(at_ms, &r));
                    if let (Some(m), Some(w)) = (now, mem_cap.as_mut()) {
                        if w.fold(at_ms, m) {
                            ended_by = Some(StopReason { state: JobState::Failed, reason: "mem_cap".into() });
                            break;
                        }
                    }
                }
            }
        }
        if detach {
            // §5.4: the job keeps running for the next k2-node process. Its
            // output files stay as they are; what the journal has (whole
            // lines only: a partial line is read again) is recorded.
            let _ = tail_tx.send(TailCmd::Detach);
            for p in tailers {
                let _ = tokio::time::timeout(Duration::from_secs(10), p).await;
            }
            // Its proxy keeps running too; the next k2-node reads its log on.
            if let Some(w) = egress_watch {
                let _ = tokio::time::timeout(Duration::from_secs(10), w).await;
            }
            for p in pumps {
                p.abort();
            }
            // The journal lock is never held while the facts lock is taken
            // (the tailers take them the other way round).
            let dropped = {
                let mut j = journal.lock().unwrap();
                let _ = j.append(
                    k2_node_proto::frames::LogStream::Sys,
                    format!("[k2-node] k2-node {} is restarting for an update; this job keeps running and the next k2-node picks it up\n", super::NODE_VERSION).as_bytes(),
                );
                j.dropped
            };
            if let Some(f) = &facts {
                f.lock().unwrap().log_dropped = dropped;
            }
            if let Some(f) = &facts {
                let snapshot = f.lock().unwrap().clone();
                self.save_run(&t, &job, gen, &snapshot);
            }
            t.ship.notify_one();
            crate::nlog!("job {job} gen {gen}: detached; it keeps running for the next k2-node");
            self.jobs.lock().unwrap().remove(&(t.slot, job.clone()));
            self.jobs_changed();
            return;
        }
        if let Some(s) = ended_by.as_ref().filter(|_| preset.is_none()) {
            {
                let mut j = journal.lock().unwrap();
                let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] stopping job: {}\n", s.reason).as_bytes());
            }
            self.proc_stop(&mut proc).await;
            status = self.proc_after_stop(&mut proc).await;
        }
        // CE-14: the last reading, before the leaf or the unit goes (its
        // `memory.peak` and `cpu.stat` go with it).
        if watch_usage {
            let (src, sampler) = (usage.source.clone(), self.opts.rss.clone());
            if let Ok(r) = tokio::task::spawn_blocking(move || crate::jobstat::read_usage(&src, sampler.as_ref())).await {
                usage.fold_last(t0.elapsed().as_millis() as u64, &r);
            }
        }
        let mut used = usage.resources(Some(mem_limit));
        // GPU jobs S4: one last GPU reading, then what it did.
        if let Some(mut g) = gpu_watch.take() {
            g.fold(&crate::jobstat::read_gpu(gpu_sys, &g.pci));
            let model = self.host.lock().unwrap().gpus.iter().find(|f| f.pci == g.pci).map(|f| f.model.clone()).unwrap_or_default();
            used.gpu = Some(g.usage(&model));
        }
        if let (Some(w), Some(g)) = (gpu_mem_watch.as_ref(), used.gpu.as_mut()) {
            w.fill(g);
        }
        // CE-19: the host at the end (the steal window runs beside the
        // reap and the artifacts).
        let host_end = easy.then(|| {
            let (at, cpus, others, extra) = (self.now(), self.facts.cores as u32, self.jobs.lock().unwrap().len().saturating_sub(1) as u32, host_extra());
            tokio::task::spawn_blocking(move || crate::jobstat::host_sample(at, cpus, others, &extra, Duration::from_secs(1)))
        });
        let peak_shown = if easy { used.peak_mem_bytes } else { None };
        let _ = t.ledger.lock().unwrap().set_state(&job, gen, JobState::Finishing, None, None);
        t.ship.notify_one();
        // V24: an OOM kill is `mem_cap` on every platform (the leaf's or
        // the unit's `memory.events`, or the unit's `oom-kill` result).
        let oom = proc.oom();
        // The wall rule (C9): the unit or the holder's group is gone before
        // anything the job wrote is read (its output's last bytes, artifacts).
        self.proc_reap(&mut proc).await;
        // What the job left running outside its group (a `setpgid` or
        // `setsid` daemon, after a cancel, a timeout or a normal end): the
        // node's own processes in its session, with its `K2_COMPUTE_JOB`,
        // or under its folder, ended and named in the job's log and its
        // record (`jobtree`; on Linux the leaf or the unit already holds
        // its tree, and this finds nothing more).
        let mut leftover_note: Option<String> = None;
        {
            let (m, grace) = (proc.mark(&job, &dirs.root), self.opts.cancel_grace.min(Duration::from_secs(5)));
            if let Ok(lines) = tokio::task::spawn_blocking(move || crate::jobtree::sweep(&m, grace)).await {
                if !lines.is_empty() {
                    crate::nlog!("job {job}: killed {} leftover process(es) it left outside its group", lines.len());
                    let text = format!("[k2-node] killed {} leftover process(es) the job left running outside its group: {}\n", lines.len(), lines.join("; "));
                    let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, text.as_bytes());
                    leftover_note = crate::jobtree::note(&lines);
                }
            }
        }
        let _ = tail_tx.send(TailCmd::Finish);
        for p in tailers {
            let _ = tokio::time::timeout(Duration::from_secs(60), p).await;
        }
        // Mac no-lan (§5.6): the proxy goes, then the summary and the list of
        // every host the job reached or tried; the summary is also a note.
        let mut egress_end: Option<(String, Vec<k2_node_proto::results::NetworkHost>)> = None;
        if let Some(mut w) = egress_watch {
            match tokio::time::timeout(Duration::from_secs(30), &mut w).await {
                Ok(Ok(Some((list, run)))) => {
                    let (summary, rows) = super::egress_run::end_lines(&list);
                    {
                        let mut j = journal.lock().unwrap();
                        for l in std::iter::once(&summary).chain(rows.iter()) {
                            let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {l}\n").as_bytes());
                        }
                    }
                    self.egress_release(&run);
                    egress_end = Some((summary, list.rows));
                }
                r => {
                    // It never finished: no summary, but nothing is left behind
                    // (and its journal handle goes).
                    if r.is_err() {
                        w.abort();
                        let _ = w.await;
                    }
                    if let Some(e) = &egress_keep {
                        self.egress_release(e);
                    }
                }
            }
        }
        for mut p in pumps {
            if tokio::time::timeout(Duration::from_secs(2), &mut p).await.is_err() {
                // Something outside the group still holds the pipe.
                p.abort();
                let _ = p.await;
            }
        }
        proc.cleanup();
        let exit = status;
        // The start stamp's task holds a journal handle: done before the
        // journal is ours alone again.
        let host_start = match host_start {
            Some(h) => h.await.ok().flatten(),
            None => None,
        };
        // `done` only with a proven exit (2026-11-16, job 265ae46f): an
        // end nobody can prove (systemd forgot the unit and no rc file
        // says, a holder that wrote no exit, an unreadable status) is
        // never reported as the job's result.
        let unknown_detail = (ended_by.is_none() && exit.is_none() && !oom && !proc.timed_out() && !proc.holder_gone()).then(|| {
            let why = match &proc {
                Proc::Unit { .. } => "systemd no longer records the job's unit and no rc file says how it ended",
                Proc::Holder { .. } => "its holder recorded no exit",
                Proc::Local { .. } => "its exit status couldn't be read",
            };
            unknown_exit_detail(adopted, why)
        });
        if let Some(d) = &unknown_detail {
            let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {d}\n").as_bytes());
            crate::nlog!("job {job} gen {gen}: {d}");
        }
        // GH#88 (0.46.20): the shim's own check failed before the command
        // ran (its loopback, its syscall wall): the node's sandbox, never
        // the job's exit. `failed/node_selfcheck` is infra: retried on
        // another node when the job allows it, and it counts against this
        // node, so the controller sets the node aside after a few in a row.
        let selfcheck = match (&proc, ended_by.is_none() && !oom) {
            (Proc::Unit { rc: Some(rc), .. }, true) => crate::wall::read_rc_check(rc),
            _ => None,
        };
        let selfcheck_detail = selfcheck.as_deref().map(selfcheck_text);
        if let Some(d) = &selfcheck_detail {
            let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {d}\n").as_bytes());
            crate::nlog!("job {job} gen {gen}: {d}");
        }
        let mut journal = Arc::try_unwrap(journal).ok().map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()));
        let (state, reason) = match ended_by {
            Some(s) => (s.state, Some(s.reason)),
            None if oom => (JobState::Failed, Some("mem_cap".to_string())),
            None if selfcheck.is_some() => (JobState::Failed, Some(SELFCHECK_FAILED.to_string())),
            // Ended at its limit while no node watched: the unit's
            // `RuntimeMaxSec` or the holder's own deadline.
            None if proc.timed_out() => (JobState::Timeout, Some("timeout".to_string())),
            None if proc.holder_gone() => (JobState::Interrupted, Some(k2_node_proto::share::codes::NODE_UPDATE.to_string())),
            // Infra, never a result: an adopted job's ends like an update's
            // interruption (no strike against the node).
            None if unknown_detail.is_some() && adopted => (JobState::Interrupted, Some(k2_node_proto::share::codes::NODE_UPDATE.to_string())),
            None if unknown_detail.is_some() => (JobState::Failed, Some(EXIT_UNKNOWN.to_string())),
            None => (JobState::Done, None),
        };
        if reason.as_deref() == Some("mem_cap") {
            if let Some(j) = journal.as_mut() {
                let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {}\n", mem_cap_detail_used(mem_limit, peak_shown)).as_bytes());
            }
        }
        if let (Some(d), Some(j)) = (gpu_mem_detail.as_ref(), journal.as_mut()) {
            let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {d}\n").as_bytes());
        }
        // Artifacts and test results: after the command (and its group)
        // are gone, before the warm slot goes back to the pool.
        let collected = if a.plan.artifacts.is_empty() {
            None
        } else {
            // CE-23: the note names the job's cwd as a job-relative path.
            let label = match cwd.strip_prefix(&dirs.root) {
                Ok(r) if r.as_os_str().is_empty() => "<job>".to_string(),
                Ok(r) => format!("<job>/{}", r.display()),
                Err(_) => "the job's working directory".to_string(),
            };
            let (globs, cwd, target, keep) = (a.plan.artifacts.clone(), cwd.clone(), target.clone(), crate::artifacts::dir(&t.paths.artifacts(), &job, gen));
            let o = tokio::task::spawn_blocking(move || {
                crate::artifacts::collect(&globs, &crate::artifacts::Roots { cwd: &cwd, target: Some(&target), cwd_label: easy.then_some(label.as_str()) }, &keep)
            })
            .await
            .ok();
            if let (Some(j), Some(o)) = (journal.as_mut(), o.as_ref()) {
                let mut line = |m: String| {
                    let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {m}\n").as_bytes());
                };
                let bytes: u64 = o.artifacts.iter().map(|x| x.bytes).sum();
                line(format!("artifacts: kept {} file(s), {} KB", o.artifacts.len(), bytes.div_ceil(1024)));
                if let Some(t) = &o.tests {
                    line(format!("tests: {} passed, {} failed, {} errors, {} skipped", t.passed, t.failed, t.errors, t.skipped));
                }
                for n in &o.notes {
                    line(format!("artifacts: {n}"));
                }
            }
            o
        };
        // CE-4, CE-14, CE-19: every end that ran carries what ran, what it
        // used and the host around it (not only `--artifact` jobs).
        let host_end = match host_end {
            Some(h) => h.await.ok(),
            None => None,
        };
        if let Some(j) = journal.as_mut().filter(|_| easy) {
            let mut line = |m: String| {
                let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {m}\n").as_bytes());
            };
            if let Some(h) = &host_end {
                line(crate::jobstat::host_line("end", h));
            }
            let mem = crate::jobstat::peak_words(&used);
            let cpu = used.cpu_ms.map(|c| format!("CPU {}.{} s ({})", c / 1000, (c % 1000) / 100, used.cpu_source)).unwrap_or_else(|| "CPU unknown".into());
            line(format!("used: {mem}, {cpu}"));
            if let Some(g) = &used.gpu {
                line(crate::jobstat::gpu_line(g));
            }
        }
        let outputs = if easy {
            let mut o = collected.unwrap_or_default();
            o.tools_used = tools_used;
            o.resources = Some(used.clone());
            o.host = Some(k2_node_proto::results::HostStamps { start: host_start, end: host_end });
            // O2 (`job-stats`, protocol 10): the series and counters.
            if t.speaks_gens() {
                o.stats = usage.stats();
            }
            Some(o.capped())
        } else {
            collected
        };
        // What the node cleared for this server's share while the job ran.
        let evicted = if t.is_owner() { Default::default() } else { self.evicted_since(t.slot, self.now() - t0.elapsed().as_secs() as i64) };
        let mut outputs = outputs;
        // The summary is a note; the whole list is `network_hosts` (an older
        // controller ignores the field).
        if let (Some((n, rows)), Some(o)) = (egress_end, outputs.as_mut()) {
            o.notes.push(n);
            o.network_hosts = rows;
        }
        // The job record says what the sweep killed (`k2 compute get`).
        if let Some(n) = leftover_note {
            let o = outputs.get_or_insert_with(Default::default);
            o.notes.insert(0, n);
        }
        outputs = outputs.map(|o| o.capped());
        if let Some(line) = evicted.line() {
            if let Some(j) = journal.as_mut() {
                let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {line}\n").as_bytes());
            }
            if let Some(o) = outputs.as_mut() {
                o.notes.insert(0, line);
            }
            outputs = outputs.map(|o| o.capped());
        }
        // A `disk_budget` stop on a slot that started big, where this job's
        // own growth stayed under the budget: a cold build would fit. A
        // protocol-12 server retries it once on a clean slot (the reason
        // stays `disk_budget`; an older server gets the plain end).
        let budget_stop = if reason.as_deref() == Some(super::disk::DISK_BUDGET) { self.disk_budget_stop(t.slot, &job, gen) } else { None };
        let cold_slot = a.plan.src.as_ref().is_some_and(|s| s.cold_slot);
        let cold_retry = budget_stop.as_ref().is_some_and(|b| super::disk::cold_retry_due(b, cold_slot, t.protocol()));
        if cold_retry {
            outputs.get_or_insert_with(Default::default).disk_budget_inherited = true;
        }
        let detail = if preset_detail.is_some() {
            preset_detail
        } else if unknown_detail.is_some() {
            unknown_detail
        } else if selfcheck_detail.is_some() {
            selfcheck_detail
        } else {
            match reason.as_deref() {
            Some("stalled") => Some(match stall_end {
                Some((rule, cpu)) => k2_node_proto::stall::detail(rule, a.plan.stall_secs.unwrap_or(0), cpu),
                None => format!("no output for {}s", a.plan.stall_secs.unwrap_or(0)),
            }),
            Some("mem_cap") => Some(mem_cap_detail_used(mem_limit, peak_shown)),
            Some(k2_node_proto::gpu::codes::GPU_MEM_CAP) => gpu_mem_detail.clone(),
            Some(refusal::DISK_LOW) => {
                let d = super::disk::disk_low_detail(self.disk_free_bytes(), self.local.lock().unwrap().policy.disk_floor_bytes);
                if let Some(j) = journal.as_mut() {
                    let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {d}\n").as_bytes());
                }
                Some(d)
            }
            Some(super::disk::DISK_BUDGET) => {
                let d = budget_stop.as_ref().map(|b| {
                    if cold_retry {
                        format!("{}. {}", b.detail, super::disk::inherited_detail(b.start_bytes, b.bytes, b.budget))
                    } else {
                        b.detail.clone()
                    }
                });
                if let (Some(j), Some(d)) = (journal.as_mut(), d.as_ref()) {
                    let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {d}\n").as_bytes());
                }
                d
            }
            Some(codes::TENANT_DISK_FULL) => {
                let d = self.tenant_disk_full_text(&t, dirs.root.clone(), target.clone(), evicted).await;
                if let Some(j) = journal.as_mut() {
                    let _ = j.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {d}\n").as_bytes());
                }
                Some(d)
            }
            Some(k2_node_proto::share::codes::NODE_UPDATE) if proc.holder_gone() => Some("the job's holder ended without saying how the job ended; its group was stopped".to_string()),
            // 0.47.6: the node's owner stopped it (jobs.kill), and why.
            Some(crate::admin::kill_note::ADMIN_KILL) => crate::admin::kill_note::take(&job, gen),
            _ => None,
            }
        };
        if adopted {
            let key = t.job_key(&job, gen);
            self.status.lock().unwrap().adopted.retain(|x| x.job != key);
        }
        self.finish_job(&t, &a, Some(&dirs), state, reason.as_deref(), detail.as_deref(), src_ran, exit, journal, lease, outputs).await;
    }

    /// The argv of a job that runs as the node user: the plan's, inside
    /// its Seatbelt profile on macOS. Refuses what this node can't wall.
    /// `proxy`: a Mac no-lan job's own egress proxy port; no-lan without
    /// one gets the `none` profile (never more).
    fn local_argv(&self, t: &Tenant, a: &Assign, network: Network, proxy: Option<u16>) -> Result<Vec<String>, String> {
        let network_none = network != Network::On;
        if network_none && !self.wall.network_none() {
            return Err(refusal::NETWORK_NONE_MESSAGE.to_string());
        }
        if !t.is_owner() && !matches!(self.wall, Wall::Seatbelt) && !self.dev_unwalled() {
            return Err(format!("{}: a tenant's job never runs without its wall", codes::TENANT_WALL_MISSING));
        }
        Ok(match &self.wall {
            Wall::Seatbelt => {
                let (dirs, sockets) = self.seatbelt_deny();
                let who = crate::wall::SeatbeltTenant {
                    slot: t.slot,
                    home: self.layout().home.clone(),
                    tenants_root: self.layout().tenants_root(),
                    own_fork: self.fork_dir_of(t, &a.fence.job_id, a.fence.generation),
                };
                let net = match (network, proxy) {
                    (Network::On, _) => crate::wall::NetworkMode::On,
                    (Network::NoLan, Some(own_port)) => crate::wall::NetworkMode::NoLanProxy { own_port },
                    _ => crate::wall::NetworkMode::None,
                };
                crate::wall::seatbelt_argv(&crate::wall::seatbelt_tenant_profile(&dirs, &sockets, net, &who), &a.plan.argv)
            }
            _ => a.plan.argv.clone(),
        })
    }

    /// A job held by a `job-hold` process (§5.2): it outlives this k2-node.
    /// stdout/stderr are the spool files' write fds.
    #[allow(clippy::too_many_arguments)]
    async fn start_held(
        &self,
        t: &Tenant,
        a: &Assign,
        cwd: &Path,
        env: &[(String, String)],
        network: Network,
        proxy: Option<u16>,
        bin: &Path,
        dir: &Path,
        out: std::os::fd::OwnedFd,
        err: std::os::fd::OwnedFd,
        deadline_unix: i64,
    ) -> Result<Proc, String> {
        let argv = self.local_argv(t, a, network, proxy)?;
        let spec = crate::hold::HoldSpec {
            v: crate::hold::HOLD_V,
            argv,
            env: env.to_vec(),
            cwd: cwd.to_path_buf(),
            deadline: deadline_unix.saturating_add(crate::hold::DEADLINE_SLACK_SECS),
            grace_ms: self.opts.cancel_grace.as_millis() as u64,
        };
        let (bin, dir2) = (bin.to_path_buf(), dir.to_path_buf());
        let facts = tokio::task::spawn_blocking(move || crate::hold::spawn(&bin, &dir2, &spec, out, err, Duration::from_secs(10)))
            .await
            .map_err(|e| format!("job holder: {e}"))??;
        Ok(Proc::Holder { facts, dir: dir.to_path_buf(), gone: false, timeout: false })
    }

    /// A plain child process (no wall, or the Seatbelt profile around it).
    fn start_local(&self, t: &Tenant, a: &Assign, cwd: &Path, env: &[(String, String)], network: Network, proxy: Option<u16>) -> Result<(Proc, Option<OutPipe>, Option<OutPipe>), String> {
        let argv = self.local_argv(t, a, network, proxy)?;
        let key = t.job_key(&a.fence.job_id, a.fence.generation);
        // R2: the ceiling is the burst where it applies; the weight keeps
        // every other leaf its guarantee.
        let cpu = self.cpu_plan(t, a, false);
        let leaf: Option<Leaf> = self.cgroups.as_ref().and_then(|cg| {
            cg.create_leaf(&key, cpu.quota_millis, cpu.weight, a.plan.limits.mem_bytes).map_err(|e| crate::nlog!("cgroup leaf for {key}: {e}")).ok()
        });
        match runner::spawn(&argv, env, cwd, leaf.as_ref()) {
            Ok(runner::Spawned { mut child, pgid, start }) => {
                let out = child.stdout.take().map(|p| Box::new(p) as OutPipe);
                let err = child.stderr.take().map(|p| Box::new(p) as OutPipe);
                Ok((Proc::Local { child, pgid, leaf, start }, out, err))
            }
            Err(e) => {
                if let Some(l) = &leaf {
                    l.remove();
                }
                Err(e)
            }
        }
    }

    /// Linux wall: the executor starts the job as the job user in its own
    /// unit; we keep the read ends of its stdout/stderr pipes. With
    /// `secrets` (SE21) a third pipe carries them to the unit's stdin: the
    /// node writes `K2SE1\n` + JSON from a blocking thread (a small pipe
    /// can't deadlock it), closes its end, and passes the read end; the
    /// `job-exec` shim reads it to EOF. No value is in argv, a unit
    /// property, D-Bus, `exec.json` or any file.
    ///
    /// `spool_err`: the node's read end of the stderr spool (`spool`'s
    /// second file). When the wall refuses the start, what systemd-run
    /// wrote there (or into the stderr pipe) goes into the error, so the
    /// job's log says why ([`start_refusal_text`]).
    #[allow(clippy::too_many_arguments)]
    async fn start_unit(
        &self,
        t: &Tenant,
        a: &Assign,
        dirs: &JobDirs,
        cwd: &Path,
        fixed_src: bool,
        env: &[(String, String)],
        rw: Vec<PathBuf>,
        network: Network,
        mem_limit: u64,
        secrets: Option<&k2_node_proto::secret::Plain>,
        spool: Option<(std::os::fd::OwnedFd, std::os::fd::OwnedFd)>,
        spool_err: Option<&std::fs::File>,
        job_uid: bool,
    ) -> Result<(Proc, Option<OutPipe>, Option<OutPipe>, Option<u32>, Option<String>), String> {
        use crate::admin::jobs::{JobAnswer, JobOp, JobStart};
        let key = t.job_key(&a.fence.job_id, a.fence.generation);
        // An adoptable job (spooled output, no secrets) gets the recording
        // shim: its exit stays provable after an update (2026-11-16).
        let rc_file = (spool.is_some() && secrets.is_none()).then(|| dirs.root.join(crate::wall::EXEC_RC));
        // The unit's cwd: under `/work/src` with the fixed mount. The node
        // keeps the host path (`RunFacts.cwd`, artifacts, adoption).
        let unit_cwd = if fixed_src { runner::unit_path(cwd, &dirs.src) } else { cwd.to_path_buf() };
        crate::wall::write_exec_spec(&dirs.root, &crate::wall::ExecSpec { argv: a.plan.argv.clone(), env: env.to_vec(), cwd: unit_cwd, stdin_env: secrets.is_some(), rc_file: rc_file.clone() })?;
        // Spool files (§5.1) where the node gave them; pipes otherwise (a
        // secret job). Either way root only relays the fds.
        let (mut fds, mut readers): (Vec<std::os::fd::OwnedFd>, Option<(std::io::PipeReader, std::io::PipeReader)>) = match spool {
            Some((o, e)) => (vec![o, e], None),
            None => {
                let (out_r, out_w) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
                let (err_r, err_w) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
                (vec![out_w.into(), err_w.into()], Some((out_r, err_r)))
            }
        };
        // The secrets pipe: its read end goes with the start; the value is
        // written only once the executor's answer shows the unit is what
        // was asked (its own uid, its GPU). An executor that ignored the
        // ask never gets a byte of it (11-07 review M8.2).
        let mut stdin_body: Option<(Vec<u8>, std::io::PipeWriter)> = None;
        if let Some(p) = secrets {
            let body = secret_pipe_body(p)?;
            let (in_r, in_w) = std::io::pipe().map_err(|e| format!("pipe: {e}"))?;
            fds.push(in_r.into());
            stdin_body = Some((body, in_w));
        }
        // Close the pipe empty and wipe the value (the unit reads EOF).
        fn withhold(b: Option<(Vec<u8>, std::io::PipeWriter)>) {
            if let Some((mut body, w)) = b {
                drop(w);
                k2_redact::wipe(&mut body);
            }
        }
        // R2: `CPUQuota` at the burst where it applies, and a `CPUWeight`
        // (only to an executor that sets it: else no burst either).
        let cpu = self.cpu_plan(t, a, true);
        let start = JobStart {
            key,
            root: dirs.root.clone(),
            rw,
            network_none: network == Network::None,
            mem_bytes: Some(mem_limit),
            cpu_millis: cpu.quota_millis,
            cpu_weight: cpu.weight.filter(|_| self.exec_cpu_weight.load(Ordering::SeqCst)),
            stop_grace_secs: self.opts.cancel_grace.as_secs().max(1),
            tenant: t.slot,
            no_lan: network == Network::NoLan,
            stdin: secrets.is_some(),
            // C11: the unit's own limit (`RuntimeMaxSec`), so a job no node
            // watches still ends at its time limit.
            max_secs: Some(a.plan.limits.max_secs.max(1)),
            // C2: a uid of its own from the slot's pool.
            job_uid,
            // GPU jobs (0.46.11): root picks and leases the device.
            gpu: a.plan.gpu,
            // 0.46.14: root makes the job's own namespace with these.
            netns_dummies: a
                .plan
                .network
                .as_ref()
                .map(|n| n.dummies.clone())
                .unwrap_or_default(),
            // 0.46.18: root skips the user-namespace rules for this unit
            // (the owner's slot only; `job_userns_refusal` checked it).
            userns: a.plan.userns,
            no_addr_filter: a.plan.no_addr_filter,
            fixed_src_mount: fixed_src,
        };
        // The write ends (and the stdin read end) go to root (and the
        // unit); ours close with the call.
        let ans = self.job_op(JobOp::Start(start), fds, Duration::from_secs(60)).await;
        let (unit, uid_index, gpu) = match ans {
            // C2: asked for its own uid, the answer must say which; an
            // executor that ignored the ask started it as the slot's user:
            // stopped at once, never left running beside others, and its
            // stdin closes empty: no secret reaches it (M8.2).
            Ok(JobAnswer::Started { unit, uid_index: None, .. }) if job_uid => {
                withhold(stdin_body.take());
                let _ = self.job_op(JobOp::Release { unit: unit.clone() }, vec![], Duration::from_secs(60)).await;
                return Err(format!("{}: the executor started {unit} without a uid of its own; stopped (update k2-node)", crate::admin::jobpool::JOB_UID_UNAVAILABLE));
            }
            // GPU jobs: asked for a GPU, the answer must name the device; an
            // executor that ignored the ask started it without one: stopped
            // at once (never a GPU job quietly on the CPU).
            Ok(JobAnswer::Started { unit, gpu: None, .. }) if a.plan.gpu.is_some() => {
                withhold(stdin_body.take());
                let _ = self.job_op(JobOp::Release { unit: unit.clone() }, vec![], Duration::from_secs(60)).await;
                return Err(format!("{}: the executor started {unit} without its GPU; stopped (update k2-node)", k2_node_proto::gpu::codes::GPU_UNAVAILABLE));
            }
            // 0.46.14: asked for dummy interfaces, the answer must name the
            // job's own namespace; an executor that ignored the ask started
            // it without them: stopped at once.
            Ok(JobAnswer::Started { unit, netns: None, .. }) if a.plan.network.as_ref().is_some_and(|n| !n.dummies.is_empty()) => {
                withhold(stdin_body.take());
                let _ = self.job_op(JobOp::Release { unit: unit.clone() }, vec![], Duration::from_secs(60)).await;
                return Err(format!("{}: the executor started {unit} without the job's own network namespace; stopped (update k2-node)", k2_node_proto::jobnet::codes::JOB_NETWORK_UNAVAILABLE));
            }
            Ok(JobAnswer::Started { unit, uid_index, gpu, .. }) => (unit, uid_index, gpu),
            Ok(JobAnswer::Refused(r)) => {
                withhold(stdin_body.take());
                // systemd-run's own message (it refused before any unit
                // existed, so neither the journal nor the unit has it):
                // what it wrote to the job's stderr by now. Root's copy of
                // the write end is closed with systemd-run, so the spool
                // read and the pipe read never wait.
                let raw = match (spool_err, readers.take()) {
                    (Some(f), _) => spool_head(f, START_STDERR_MAX),
                    (None, Some((_, err_r))) => pipe_now(err_r, START_STDERR_MAX),
                    (None, None) => Vec::new(),
                };
                return Err(format!("the job wall refused to start it: {}: {}{}", r.code, r.message, start_refusal_text(&r.message, &raw)));
            }
            Ok(other) => {
                withhold(stdin_body.take());
                return Err(format!("unexpected executor answer: {other:?}"));
            }
            Err(e) => {
                withhold(stdin_body.take());
                return Err(format!("couldn't start the job unit: {e}"));
            }
        };
        // The unit is the one asked for: now the value goes to its stdin,
        // from a blocking thread (a small pipe can't deadlock us).
        if let Some((mut body, mut in_w)) = stdin_body.take() {
            std::thread::spawn(move || {
                use std::io::Write;
                // EPIPE (the unit ended) just ends the write.
                let _ = in_w.write_all(&body);
                drop(in_w);
                k2_redact::wipe(&mut body);
            });
        }
        let rx = |r: std::io::PipeReader| -> Option<OutPipe> {
            tokio::net::unix::pipe::Receiver::from_owned_fd(std::os::fd::OwnedFd::from(r)).ok().map(|p| Box::new(p) as OutPipe)
        };
        Ok(match readers {
            Some((out_r, err_r)) => (Proc::Unit { unit, last: None, cg: None, rc: rc_file }, rx(out_r), rx(err_r), uid_index, gpu),
            None => (Proc::Unit { unit, last: None, cg: None, rc: rc_file }, None, None, uid_index, gpu),
        })
    }

    /// The command ended: its exit (code or signal).
    async fn proc_wait(&self, p: &mut Proc) -> Option<ExitInfo> {
        match p {
            Proc::Local { child, .. } => child.wait().await.ok().map(|s| {
                use std::os::unix::process::ExitStatusExt;
                ExitInfo { code: s.code(), signal: s.signal() }
            }),
            Proc::Unit { unit, last, rc, .. } => {
                let s = self.unit_wait_end(unit).await;
                let e = unit_exit(&s, rc.as_deref());
                *last = Some(s);
                e
            }
            Proc::Holder { facts, dir, gone, timeout } => loop {
                // The holder writes `exit.json` when the job ended; a holder
                // that's gone without one ends the wait too (C7).
                if let Some(x) = crate::hold::read_exit(dir) {
                    *timeout = x.timeout;
                    return (x.code.is_some() || x.signal.is_some()).then_some(ExitInfo { code: x.code, signal: x.signal });
                }
                if !crate::hold::alive(facts.pid, facts.start) {
                    if let Some(x) = crate::hold::read_exit(dir) {
                        *timeout = x.timeout;
                        return (x.code.is_some() || x.signal.is_some()).then_some(ExitInfo { code: x.code, signal: x.signal });
                    }
                    *gone = true;
                    return None;
                }
                tokio::time::sleep(Duration::from_millis(spool::POLL_MS)).await;
            },
        }
    }

    /// SIGTERM everything, SIGKILL after the grace period.
    async fn proc_stop(&self, p: &mut Proc) {
        match p {
            Proc::Local { child, pgid, leaf, .. } => runner::stop_group(child, *pgid, leaf.as_ref(), self.opts.cancel_grace).await,
            Proc::Unit { unit, .. } => {
                let _ = self.job_op(crate::admin::jobs::JobOp::Stop { unit: unit.clone() }, vec![], Duration::from_secs(30)).await;
            }
            // The holder does the grace (SIGTERM, then SIGKILL).
            Proc::Holder { facts, .. } => {
                if !crate::hold::terminate(facts.pid, facts.start) {
                    crate::hold::kill_job_group(facts);
                }
            }
        }
    }

    /// The exit after a stop (bounded: a unit we can't read ends anyway).
    async fn proc_after_stop(&self, p: &mut Proc) -> Option<ExitInfo> {
        let cap = self.opts.cancel_grace + Duration::from_secs(30);
        tokio::time::timeout(cap, self.proc_wait(p)).await.ok().flatten()
    }

    /// After the command: nothing it started may live on.
    async fn proc_reap(&self, p: &mut Proc) {
        match p {
            Proc::Local { pgid, leaf, .. } => runner::reap_group(*pgid, leaf.as_ref()),
            Proc::Holder { facts, dir, .. } => {
                // A holder kills what's left of the group before it writes
                // `exit.json` and exits. One still there is stopped (it
                // does the grace); one gone without `exit.json` left the
                // group to us.
                let deadline = tokio::time::Instant::now() + self.opts.cancel_grace + Duration::from_secs(5);
                while crate::hold::alive(facts.pid, facts.start) && tokio::time::Instant::now() < deadline {
                    crate::hold::terminate(facts.pid, facts.start);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                if crate::hold::alive(facts.pid, facts.start) {
                    // SAFETY: a checked pid (alive with its start time just above).
                    unsafe { libc::kill(facts.pid as i32, libc::SIGKILL) };
                    crate::hold::kill_job_group(facts);
                } else if crate::hold::read_exit(dir).is_none() {
                    crate::hold::kill_job_group(facts);
                }
            }
            Proc::Unit { unit, .. } => {
                // `release` doesn't wait (V58): poll until the unit is
                // stopped, so nothing of the job still runs while the node
                // reads its tree (artifacts, slots), then forget it.
                if let Err(e) = self.job_op(crate::admin::jobs::JobOp::Release { unit: unit.clone() }, vec![], Duration::from_secs(60)).await {
                    crate::nlog!("release {unit}: {e}");
                }
                let deadline = tokio::time::Instant::now() + self.opts.cancel_grace + Duration::from_secs(60);
                loop {
                    match self.unit_status(unit).await {
                        Some(s) if s.loaded && s.active_state != "inactive" && s.active_state != "failed" => {}
                        Some(s) => {
                            if s.loaded {
                                let _ = self.job_op(crate::admin::jobs::JobOp::Release { unit: unit.clone() }, vec![], Duration::from_secs(60)).await;
                            }
                            break;
                        }
                        None => {}
                    }
                    if tokio::time::Instant::now() >= deadline {
                        crate::nlog!("{unit} didn't stop within its stop timeout");
                        break;
                    }
                    tokio::time::sleep(self.opts.unit_poll).await;
                }
            }
        }
    }

    /// The job's toolchains. `Err((state, reason, detail))` ends the job.
    async fn resolve_toolchains(
        self: &Arc<Self>,
        a: &Assign,
        dirs: &JobDirs,
        journal: &mut JournalWriter,
        stop: &mut watch::Receiver<Option<StopReason>>,
        server: crate::packages::RequestServer,
    ) -> Result<crate::toolchain::Resolved, (JobState, String, String)> {
        use crate::toolchain;
        // Same parser as the controller: an unsupported or malformed need
        // fails the job before anything runs (never dropped).
        let explicit = k2_node_proto::needs::parse_all(&a.plan.needs).map_err(|e| (JobState::Failed, e.code.to_string(), e.message))?;
        let repo_files = a.plan.src.is_some() && self.local.lock().unwrap().policy.repo_toolchains;
        let (repo, skipped, rust_file) = if repo_files {
            let (r, s) = toolchain::declared_in_repo(&dirs.src);
            (r, s, toolchain::rust_toolchain_file(&dirs.src))
        } else {
            (Vec::new(), Vec::new(), None)
        };
        let mut log = |m: &str| {
            let _ = journal.append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {m}
").as_bytes());
        };
        for s in &skipped {
            log(&format!("toolchains: skipped {s}"));
        }
        if explicit.is_empty() && repo.is_empty() && rust_file.is_none() && a.plan.packages.is_empty() {
            return Ok(toolchain::Resolved::default());
        }
        let wanted: Vec<String> = explicit
            .iter()
            .map(|n| n.token())
            .chain(repo.iter().map(|(n, src)| format!("{} ({src})", n.token())))
            .chain(rust_file.iter().map(|r| format!("rust@{} (rust-toolchain)", r.channel)))
            .collect();
        log(&format!("toolchains: {}", wanted.join(", ")));
        let _guard = self.tool_lock.lock().await;
        let mut tc = self.toolchains();
        // A moving channel isn't moved under another running job (this
        // job's own entry doesn't count).
        let me = (a.plan.job_id.clone(), a.fence.generation);
        tc.busy_channels = self.jobs.lock().unwrap().iter().filter(|((_, id), j)| !(*id == me.0 && j.generation == me.1)).flat_map(|(_, j)| j.rust.clone()).collect();
        tc.server = server;
        tc.plan_packages = a.plan.packages.clone();
        let r = {
            let fut = tc.resolve(&explicit, &repo, rust_file.as_ref(), &mut log);
            tokio::pin!(fut);
            let mut stop_open = true;
            loop {
                tokio::select! {
                    r = &mut fut => break Some(r),
                    c = stop.changed(), if stop_open => {
                        if c.is_err() {
                            stop_open = false;
                        } else if stop.borrow().is_some() {
                            break None;
                        }
                    }
                }
            }
        };
        let Some(r) = r else {
            let s = stop.borrow().clone().unwrap_or(StopReason { state: JobState::Cancelled, reason: "cancelled".into() });
            return Err((s.state, s.reason, "stopped while installing toolchains".into()));
        };
        match r {
            Ok(res) => {
                // What this job uses now: never moved under it.
                let mut used: Vec<String> = explicit.iter().filter_map(|n| match n {
                    k2_node_proto::needs::Need::Rust { channel, .. } => Some(channel.clone()),
                    _ => None,
                }).collect();
                used.extend(rust_file.as_ref().map(|r| r.channel.clone()));
                if let Some((_, j)) = self.jobs.lock().unwrap().iter_mut().find(|((_, id), j)| *id == me.0 && j.generation == me.1 && j.workspace == a.plan.workspace_id) {
                    j.rust = used;
                }
                for n in &res.notes {
                    log(&format!("toolchains: {n}"));
                }
                if res.installed_any {
                    // CE-18: back under the tool-cache cap, then re-probe.
                    let node = self.clone();
                    tokio::spawn(async move {
                        node.toolchain_gc().await;
                        node.probe_tools().await
                    });
                }
                Ok(res)
            }
            Err((code, detail)) => Err((JobState::Failed, code.to_string(), detail)),
        }
    }

    /// SE18: send `secret_need` with a fresh one-time key and wait (≤ 60 s)
    /// for this attempt's answer. A cancel ends the wait; no session, a
    /// dropped link or the timeout is `secret_unavailable` (the retry asks
    /// again). The answer must open with this key and binding and name
    /// exactly the plan's env names (SE20). `Err((state, code, detail))`.
    async fn pull_secrets(
        &self,
        t: &Tenant,
        a: &Assign,
        unit_mode: bool,
        env: &[(String, String)],
        stop: &mut watch::Receiver<Option<StopReason>>,
    ) -> Result<k2_node_proto::secret::Plain, (JobState, String, String)> {
        use k2_node_proto::secret::{codes, NodeKey};
        let failed = |code: &str, detail: String| (JobState::Failed, code.to_string(), detail);
        if !cfg!(target_os = "linux") {
            return Err(failed(codes::LINUX_ONLY, "secret env runs only on Linux nodes in this release".into()));
        }
        if !unit_mode {
            return Err(failed(codes::NEEDS_WALL, "secret env needs the job wall (sudo k2-node setup)".into()));
        }
        if !self.exec_stdin.load(Ordering::SeqCst) {
            return Err(failed(codes::NEEDS_UPDATE, "the node's root executor can't pass secret env yet (update k2-node)".into()));
        }
        let job = a.fence.job_id.clone();
        let gen = a.fence.generation;
        let controller_fp = t.pin.lock().unwrap().as_ref().map(|p| p.controller_fp.clone()).ok_or_else(|| failed(codes::UNAVAILABLE, "no server pin".into()))?;
        let key = NodeKey::generate().map_err(|e| failed(codes::UNAVAILABLE, e))?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        t.hub.secrets.lock().unwrap().insert((job.clone(), gen), tx);
        let epoch = *t.hub.connected.borrow();
        let need = k2_node_proto::frames::SecretNeed { job_id: job.clone(), generation: gen, attempt: a.fence.attempt, plan_digest: a.fence.plan_digest.clone(), epk: key.public_b64() };
        let sent = epoch != 0 && t.speaks_secrets() && t.hub.send(Frame::SecretNeed(need));
        let answer = if !sent {
            None
        } else {
            let mut connected = t.hub.connected.subscribe();
            let deadline = tokio::time::sleep(self.opts.secret_wait);
            tokio::pin!(deadline);
            tokio::pin!(rx);
            let mut stop_open = true;
            loop {
                tokio::select! {
                    r = &mut rx => break r.ok().map(Ok),
                    _ = &mut deadline => break None,
                    r = connected.changed() => {
                        if r.is_err() || *connected.borrow() != epoch { break None; }
                    }
                    c = stop.changed(), if stop_open => {
                        if c.is_err() {
                            stop_open = false;
                        } else if let Some(s) = stop.borrow().clone() {
                            break Some(Err(s));
                        }
                    }
                }
            }
        };
        t.hub.secrets.lock().unwrap().remove(&(job.clone(), gen));
        let answer = match answer {
            None => return Err(failed(codes::UNAVAILABLE, format!("no answer from the server within {}s (or the link dropped)", self.opts.secret_wait.as_secs()))),
            Some(Err(s)) => return Err((s.state, s.reason, "stopped while waiting for the secret env".into())),
            Some(Ok(a)) => a,
        };
        let env_msg = match answer {
            crate::node::tenant::SecretAnswer::Refused(r) => {
                // Only codes K2 defines pass through (a server can't make up reasons).
                let known = [
                    codes::NOT_GRANTED,
                    codes::NOT_ACTIVE,
                    codes::ATTEMPT_STALE,
                    codes::ALREADY_RUNNING,
                    codes::TOO_LARGE,
                    codes::VAULT_LOCKED,
                    codes::UNAVAILABLE,
                ];
                let code = known.iter().find(|c| **c == r.code).copied().unwrap_or(codes::UNAVAILABLE);
                let detail: String = r.message.chars().filter(|c| !c.is_control()).take(300).collect();
                return Err(failed(code, format!("the server refused: {detail}")));
            }
            crate::node::tenant::SecretAnswer::Env(e) => e,
        };
        let binding = k2_node_proto::secret::Binding {
            controller_fp,
            node_fp: self.key.fingerprint(),
            job_id: job.clone(),
            generation: gen,
            attempt: a.fence.attempt,
            plan_digest: a.fence.plan_digest.clone(),
        };
        let plain = key.open(&env_msg.epk, &env_msg.ct, &binding).map_err(|e| failed(codes::PAYLOAD_MISMATCH, e))?;
        check_secret_names(&plain, &a.plan.secret_env, env).map_err(|e| failed(codes::PAYLOAD_MISMATCH, e))?;
        Ok(plain)
    }

    /// The CPUs a job may use (CE-15): its `--cpus` rounded up, else the
    /// node's default share for its server (`caps.cpu ÷ parallel_max`, the
    /// reservation `used` counts), at least 1.
    pub(super) fn job_cpus(&self, t: &Tenant, a: &Assign) -> u64 {
        if let Some(m) = a.plan.limits.cpu_millis.filter(|m| *m > 0) {
            return m.div_ceil(1000).max(1);
        }
        let l = self.local.lock().unwrap();
        let (cpu, _, par) = self.caps(t, &l);
        (cpu / u64::from(par.max(1)) / 1000).max(1)
    }

    /// Every need of a running or queued job on this node (every
    /// server's): the tool-cache cap never removes one of them.
    fn needs_in_use(&self) -> Vec<k2_node_proto::needs::Need> {
        let running = self.running_by_tenant();
        let mut out = Vec::new();
        for t in self.tenants() {
            let l = t.ledger.lock().unwrap();
            let mut rows = l.queued().unwrap_or_default();
            for id in running.get(&t.slot).into_iter().flatten() {
                rows.extend(l.latest(id).ok().flatten());
            }
            for r in rows {
                // A need list that doesn't parse protects nothing more than
                // its job (which fails anyway); the parse is the job's own.
                out.extend(k2_node_proto::needs::parse_all(&r.plan.needs).unwrap_or_default());
            }
        }
        out
    }

    /// CE-18: over the policy's `toolchain_budget_gb`, remove the least
    /// recently used tool versions nothing running or queued needs, each
    /// logged. One at a time with installs (the tool lock).
    pub async fn toolchain_gc(&self) {
        let _guard = self.tool_lock.lock().await;
        let budget = self.local.lock().unwrap().policy.toolchain_budget_bytes;
        let (tc, needs, now) = (self.toolchains(), self.needs_in_use(), self.now());
        let gone = tokio::task::spawn_blocking(move || tc.gc_to_budget(budget, &needs, now)).await.unwrap_or_default();
        for v in &gone {
            crate::nlog!("toolchain cap ({}): removed {} ({} MiB, last used at {})", super::disk::gib(budget), v.key, v.bytes >> 20, v.last_used);
        }
    }

    /// Where a job's spool files live: node-only state (Linux; the wall's
    /// units can't reach it), or the job's own folder behind Seatbelt (the
    /// profile denies `state/` to the job, and its writes go through an fd
    /// it inherited; the node never follows a link there and checks the
    /// inode on every reopen).
    pub(super) fn spool_dir(&self, t: &Tenant, dirs: &JobDirs) -> PathBuf {
        if matches!(self.wall, Wall::Seatbelt) {
            dirs.root.join(".k2-spool")
        } else {
            t.paths.state().join("spool")
        }
    }

    /// A job's holder folder (node-only).
    pub(super) fn hold_dir(&self, t: &Tenant, key: &str) -> PathBuf {
        t.paths.state().join("hold").join(key)
    }

    /// Record a job's run facts (best effort: a failed write only means
    /// a restart can't adopt it, which is today's behaviour).
    pub(super) fn save_run(&self, t: &Tenant, job: &str, gen: u32, f: &RunFacts) {
        match serde_json::to_string(f) {
            Ok(j) => {
                if let Err(e) = t.ledger.lock().unwrap().set_run(job, gen, &j) {
                    crate::nlog!("job {job} gen {gen}: run facts: {e}");
                }
            }
            Err(e) => crate::nlog!("job {job} gen {gen}: run facts: {e}"),
        }
    }

    /// The job can be left running for the next k2-node process (§5.4).
    pub(super) fn set_adoptable(&self, slot: k2_node_proto::share::Slot, job: &str, gen: u32) {
        if let Some(j) = self.jobs.lock().unwrap().get_mut(&(slot, job.to_string())).filter(|j| j.generation == gen) {
            j.adoptable = true;
        }
    }

    /// Delete an attempt's spool files and holder folder.
    pub(super) fn forget_run_files(&self, t: &Tenant, job: &str, gen: u32) {
        let key = t.job_key(job, gen);
        let dirs = JobDirs::new(t.paths.job_dir(job, gen));
        let sd = self.spool_dir(t, &dirs);
        for ext in ["out", "err"] {
            let p = sd.join(format!("{key}.{ext}"));
            if std::fs::symlink_metadata(&p).is_ok() {
                let _ = std::fs::remove_file(&p);
            }
        }
        let hd = self.hold_dir(t, &key);
        if std::fs::symlink_metadata(&hd).is_ok_and(|m| m.is_dir()) {
            let _ = std::fs::remove_dir_all(&hd);
        }
    }

    /// Tail one spool file into the journal (§5.1).
    pub(super) fn spawn_tailer(self: &Arc<Self>, c: TailCtx) -> tokio::task::JoinHandle<()> {
        let node = self.clone();
        tokio::spawn(async move {
            let TailCtx { t, journal, last, t0, stream, facts, mut cmd, job, gen, mut tail } = c;
            let mut lines = LineBuf::default();
            let mut persisted = tail.read;
            let name = if stream == k2_node_proto::frames::LogStream::Err { "stderr" } else { "stdout" };
            let note = |m: String| {
                let _ = journal.lock().unwrap().append(k2_node_proto::frames::LogStream::Sys, format!("[k2-node] {m}
").as_bytes());
            };
            loop {
                let mode = *cmd.borrow();
                // Everything there now (bounded per pass while the job runs:
                // a flooding job never keeps the tailer from its checks).
                let mut passes = 0;
                loop {
                    passes += 1;
                    let seen = tail.poll(k2_node_proto::frames::MAX_LOG_CHUNK * 4);
                    let flush = |b: &[u8]| {
                        if !b.is_empty() {
                            let _ = journal.lock().unwrap().append(stream, b);
                            t.ship.notify_one();
                        }
                    };
                    match seen {
                        Ok(spool::Seen::Data(b)) => {
                            flush(&lines.push(&b));
                            last.store(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                        }
                        Ok(spool::Seen::Shrunk { from, to }) => {
                            flush(&lines.take_all());
                            note(format!("the job's {name} file shrank from {from} to {to} bytes (the job truncated it); reading on from there"));
                        }
                        Ok(spool::Seen::Jumped { from, to }) => {
                            flush(&lines.take_all());
                            note(format!("the job's {name} file jumped ahead by {} bytes; that part was skipped", to - from));
                        }
                        Ok(spool::Seen::Nothing) => break,
                        Err(e) => {
                            note(format!("reading the job's {name}: {e}"));
                            break;
                        }
                    }
                    if mode != TailCmd::Finish && passes >= 64 {
                        break;
                    }
                }
                if mode == TailCmd::Finish {
                    let rest = lines.take_all();
                    if !rest.is_empty() {
                        let _ = journal.lock().unwrap().append(stream, &rest);
                        t.ship.notify_one();
                    }
                }
                // How far the journal really got: a held partial line is
                // read again by the next process (≤ one repeated chunk on a
                // crash between the journal and this write, §5.1).
                let flushed = tail.read - lines.held_len() as u64;
                if flushed != persisted {
                    if let Some(f) = &facts {
                        let dropped = journal.lock().unwrap().dropped;
                        let snapshot = {
                            let mut g = f.lock().unwrap();
                            match stream {
                                k2_node_proto::frames::LogStream::Err => {
                                    if let Some(s) = g.err.as_mut() {
                                        s.off = flushed;
                                    }
                                }
                                _ => {
                                    if let Some(s) = g.out.as_mut() {
                                        s.off = flushed;
                                    }
                                }
                            }
                            g.log_dropped = dropped;
                            g.clone()
                        };
                        node.save_run(&t, &job, gen, &snapshot);
                    }
                    persisted = flushed;
                    if let Some(e) = tail.give_back(flushed) {
                        crate::nlog!("job {job}: can't punch holes in its {name} file ({e}); it grows until the job ends");
                        node.status.lock().unwrap().spool_punch_error = Some(e);
                    }
                }
                if mode != TailCmd::Run {
                    return;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(spool::POLL_MS)) => {}
                    r = cmd.changed() => {
                        if r.is_err() {
                            return;
                        }
                    }
                }
            }
        })
    }

    fn take_smoke_lock(&self, job: &str) {
        let path = self.local.lock().unwrap().policy.write_smoke_lock.clone();
        if let Some(p) = path {
            let now = self.now();
            self.smoke.lock().unwrap().acquire(&p, job, now);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn finish_job(
        self: &Arc<Self>,
        t: &Tenant,
        a: &Assign,
        dirs: Option<&JobDirs>,
        state: JobState,
        reason: Option<&str>,
        detail: Option<&str>,
        src: Option<SrcRan>,
        exit: Option<ExitInfo>,
        journal: Option<JournalWriter>,
        lease: Option<Lease>,
        outputs: Option<Outputs>,
    ) {
        let job = &a.fence.job_id;
        let gen = a.fence.generation;
        // Git access: its credential helper stops and its socket goes.
        self.git_helper_drop(t, job, gen);
        // Its project's build caches may be evicted again.
        self.project_cache_give_back(t.slot, job, gen);
        // Its output files and holder folder (§5.1, §5.2) go with it: the
        // journal has what was in them.
        self.forget_run_files(t, job, gen);
        // Review B-H1: a secret attempt's tree (home, checkout, target,
        // caches, tmp) goes now, while the job still counts as running, so
        // no other workspace's job (same uid) starts before it's gone. Only
        // the node-only journal stays (it may not be shipped yet).
        // Round 2, item 2: fail closed. If the delete fails, the slot stays
        // held (a stand-in for a secret job of an unknown workspace takes
        // this job's place before it leaves the running map) and the delete
        // is retried until it works.
        let mut secret_tree_left: Option<PathBuf> = None;
        if !a.plan.secret_env.is_empty() {
            if let Some(d) = dirs {
                let (sock, walled, slot, root) = (self.opts.admin_socket.clone(), matches!(self.wall, Wall::JobUser { .. }), t.slot, d.root.clone());
                let r = tokio::task::spawn_blocking(move || super::disk::delete_secret_tree(&sock, walled, slot, &root)).await;
                match r {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => {
                        crate::nlog!("job {job} gen {gen}: its secret attempt's folder isn't deleted yet ({e}); slot {} stays held until it is", t.slot);
                        secret_tree_left = Some(d.root.clone());
                    }
                    Err(e) => {
                        crate::nlog!("job {job} gen {gen}: deleting its secret attempt's folder: {e}; slot {} stays held", t.slot);
                        secret_tree_left = Some(d.root.clone());
                    }
                }
            }
        }
        // SE23: a secret job's detail and test summary go through its
        // redactor too (the journal holds it); kept artifacts are the
        // job's own bytes and are never rewritten (SV10).
        let redactor = journal.as_ref().and_then(|j| j.redactor().cloned());
        let detail_red = match (&redactor, detail) {
            (Some(r), Some(d)) => Some(r.redact_str(d)),
            _ => detail.map(str::to_string),
        };
        let detail = detail_red.as_deref();
        let outputs = match (&redactor, outputs) {
            (Some(r), Some(o)) => Some(redact_outputs(r, o)),
            (_, o) => o,
        };
        let (log_sha, log_bytes, truncated, log_seq) = match journal {
            Some(mut j) => match j.finish() {
                Ok((s, b, t)) => (s, b, t, j.seq),
                Err(_) => (String::new(), j.bytes, false, j.seq),
            },
            None => (crypto::sha256_hex(b""), 0, false, 0),
        };
        let mut held = None;
        if let (Some(l), Some(s)) = (&lease, &a.plan.src) {
            let pc = t.paths.project_cache(&t.folder_key(&a.plan.workspace_id, &s.project_key));
            held = l.slot.and_then(|_| self.unhold_slot(&l.dir));
            self.slots.lock().unwrap().release(&pc, l, Some(&s.commit));
        }
        let now = self.now();
        let started_at = t.ledger.lock().unwrap().get(job, gen).ok().flatten().and_then(|r| r.started_at);
        let pin = t.pin.lock().unwrap().clone();
        let mut env_names: Vec<String> = k2_node_proto::env::NODE_SET_VARS
            .iter()
            .filter(|n| !matches!(**n, "K2_SECRETS_DIR"))
            // Protocol 7's host variables only where the job got them (an
            // older server's receipts stay as they were).
            .filter(|n| t.speaks_host() || !n.starts_with("K2_NODE_"))
            // 0.47.6's bun cache name only where the server is a protocol-12
            // one (an older server's receipts stay as they were, V66).
            .filter(|n| **n != "BUN_INSTALL_CACHE_DIR" || t.protocol() >= RECEIPT_BUN_CACHE_PROTOCOL)
            .map(|s| s.to_string())
            .chain(a.plan.env.keys().cloned())
            .collect();
        if self.job_cache_holds.lock().unwrap().contains_key(&(t.slot, job.clone(), gen)) {
            env_names.push(k2_node_proto::cache::ENV_JOB_CACHE.to_string());
        }
        // 0.47.6: the CPU hints this node set itself, as with_job_hints set
        // them (an easy-mode job only), so a signer sees them.
        if t.speaks_easy() {
            env_names.extend(k2_node_proto::env::node_hint_names(&a.plan.env));
        }
        env_names.sort();
        env_names.dedup();
        // Receipt v2 (protocol 9) when the plan asked and the start-time
        // facts are here; otherwise v1, exactly as before (V7).
        let run = self.take_ci_run(t, job, gen);
        let run = match (a.plan.receipt_v, run) {
            (Some(k2_node_proto::frames::RECEIPT_V2), Some(r)) => Some(r),
            (Some(k2_node_proto::frames::RECEIPT_V2), None) => {
                crate::nlog!("receipt for {job} gen {gen}: no start-time facts for receipt v2; it is signed as v1");
                None
            }
            _ => None,
        };
        let receipt = Receipt {
            v: if run.is_some() { k2_node_proto::frames::RECEIPT_V2 } else { k2_node_proto::frames::RECEIPT_V1 },
            job_id: job.clone(),
            attempt: a.fence.attempt,
            generation: gen,
            plan_digest: a.fence.plan_digest.clone(),
            node_fp: self.key.fingerprint(),
            controller_fp: pin.map(|p| p.controller_fp).unwrap_or_default(),
            workspace_id: a.plan.workspace_id.clone(),
            argv_sha256: k2_node_proto::frames::argv_sha256(&a.plan.argv),
            env_names,
            src: src.clone(),
            tools: self.tools.lock().unwrap().clone(),
            boot_id: self.opts.clock.boot_id(),
            started_at,
            ended_at: now,
            state,
            exit: exit.clone(),
            log: ReceiptLog { sha256: log_sha, bytes: log_bytes, truncated },
            artifacts: outputs.as_ref().map(|o| o.artifacts.clone()).unwrap_or_default(),
            // SE29: names only.
            secret_env: a.plan.secret_env.clone(),
            tools_used: outputs.as_ref().map(|o| o.tools_used.clone()).unwrap_or_default(),
            run,
            kind: None,
            cache: None,
        };
        let signed = SignedReceipt::sign(&self.key, &receipt);
        if let Err(e) = &signed {
            crate::nlog!("receipt for {job}: {e}");
        }
        // Build statement (prd-compute-build-attestations-v1 S2): made from
        // the receipt just signed, in this same step, outside the job's wall.
        let (provenance, prov_note) = match self.sign_provenance(t, a, signed.as_ref().ok()) {
            super::provenance::Outcome::Signed(d) => (Some(d), None),
            super::provenance::Outcome::NotAsked | super::provenance::Outcome::NoArtifacts => (None, None),
            super::provenance::Outcome::Failed(e) => {
                crate::nlog!("build statement for {job} gen {gen}: {e}; its receipt is signed alone");
                (None, Some(format!("no build statement: {e}; the receipt is signed alone")))
            }
        };
        // Cache generations (B1): the fork is saved or dropped now that the
        // job's processes are gone and its receipt names it (§4.1.4).
        let tests_failed = outputs.as_ref().and_then(|o| o.tests.as_ref()).map(|t| t.failed + t.errors).unwrap_or(0);
        let cache = self.gens_finish(t, a, state, reason, exit.as_ref(), tests_failed, signed.as_ref().ok()).await;
        if let Some(c) = &cache {
            crate::nlog!("job {job} gen {gen}: cache {}", c.why);
        }
        let mut outputs = match (outputs, cache) {
            (Some(mut o), Some(c)) => {
                o.cache = Some(c);
                Some(o)
            }
            (o, _) => o,
        };
        if let (Some(o), Some(n)) = (outputs.as_mut(), prov_note) {
            if o.notes.len() >= k2_node_proto::results::MAX_NOTES {
                o.notes.pop();
            }
            o.notes.push(n);
        }
        let record = || {
            self.record_finish(t, job, gen, state, reason, detail, exit.as_ref(), log_seq, now, src.as_ref(), outputs.as_ref(), signed.as_ref().ok(), provenance.as_ref())
        };
        let mut recorded = record();
        let gone = || {
            if let Some(root) = secret_tree_left.clone() {
                // The stand-in goes in first: no moment with the slot free.
                self.hold_lingering(t.slot, vec![super::Linger { key: format!("{job}-g{gen}"), unit: None, tree: Some(root) }]);
            }
            self.jobs.lock().unwrap().remove(&(t.slot, job.clone()));
            if self.jobs.lock().unwrap().is_empty() {
                self.smoke.lock().unwrap().release();
            }
            self.jobs_changed();
        };
        let landed = recorded.is_ok();
        if landed {
            gone();
        }
        if matches!(recorded, Ok(false)) {
            // Another end stands (review B F2: a sweep that raced the
            // runner); nothing was written and nothing more is sent.
            crate::nlog!("job {job} gen {gen} had already ended; this {} end isn't recorded", state.as_str());
        }
        // The big parts of the dir go now (module `disk`): before any
        // retry, since a full disk is the usual reason a write failed.
        if let Some(d) = dirs {
            self.strip_job_dir(t, &d.root, a.plan.src.as_ref().map(|s| t.folder_key(&a.plan.workspace_id, &s.project_key)).as_deref(), super::disk::JOB_END_KEEP).await;
        }
        // A job never stays `running` because its finish didn't land (rig4,
        // 2026-10-21: a full disk). Its server hears the end from memory at
        // once; the row is retried, backing off, until it lands (then the
        // shipper sends it again with its receipt). The job stays counted
        // (nothing new takes its place) until then.
        if let Err(e) = &recorded {
            crate::nlog!("ledger finish {job}: {e}; telling the server from memory and retrying");
            t.hub.send(Frame::State(k2_node_proto::frames::StateUpdate {
                queue: None,
                job_id: job.clone(),
                generation: gen,
                state,
                reason: reason.map(str::to_string),
                detail: detail.map(str::to_string),
                at: now,
                exit: exit.clone(),
                src: src.clone(),
                log_seq,
                outputs: outputs.clone(),
            }));
        }
        let mut tries = 0u32;
        while let Err(e) = &recorded {
            tries += 1;
            if tries % 30 == 0 {
                crate::nlog!("ledger finish {job}: still failing after {tries} tries: {e}");
            }
            tokio::time::sleep(finish_backoff(self.opts.disk_poll, tries)).await;
            recorded = record();
        }
        if tries > 0 {
            crate::nlog!("ledger finish {job}: landed after {tries} retries");
            t.ship.notify_one();
        }
        if !landed {
            gone();
        }
        if let Some(l) = lease.as_ref().filter(|l| l.slot.is_some()) {
            self.after_slot_use(&l.dir, held).await;
        }
        // The job cache goes back last: its unit is gone, so nothing writes
        // it while it's measured, and it's never evicted under the job.
        let held = self.job_cache_holds.lock().unwrap().remove(&(t.slot, job.clone(), gen));
        if let Some(h) = held {
            self.job_cache_close(h).await;
        }
    }

    /// The terminal row and its receipt, in one transaction (the shipper
    /// never sees a terminal row without its receipt). `Ok(false)`: the
    /// attempt had already ended; nothing was written.
    #[allow(clippy::too_many_arguments)]
    fn record_finish(
        &self,
        t: &Tenant,
        job: &str,
        gen: u32,
        state: JobState,
        reason: Option<&str>,
        detail: Option<&str>,
        exit: Option<&ExitInfo>,
        log_seq: u64,
        now: i64,
        src: Option<&SrcRan>,
        outputs: Option<&Outputs>,
        signed: Option<&SignedReceipt>,
        provenance: Option<&k2_node_proto::provenance::Dsse>,
    ) -> Result<bool, String> {
        #[cfg(test)]
        if job == tests::FINISH_FAILS_JOB && tests::FINISH_FAILS.load(Ordering::SeqCst) > 0 {
            tests::FINISH_FAILS.fetch_sub(1, Ordering::SeqCst);
            return Err("database or disk is full (test)".into());
        }
        t.ledger.lock().unwrap().end_attempt(job, gen, state, reason, detail, exit, log_seq, now, src, outputs, signed, provenance)
    }
}

/// A secret job's redactor (SE23) and the names whose values are too short
/// to redact (under [`k2_redact::SURFACE_MIN_LEN`]).
pub fn job_redactor(p: &k2_node_proto::secret::Plain) -> (Arc<k2_redact::Redactor>, Vec<String>) {
    let mut short = Vec::new();
    let mut entries: Vec<(&str, &[u8])> = Vec::new();
    for (k, v) in &p.0 {
        if v.len() < k2_redact::SURFACE_MIN_LEN {
            short.push(k.clone());
        } else {
            entries.push((k.as_str(), v.as_bytes()));
        }
    }
    (Arc::new(k2_redact::Redactor::new(entries)), short)
}

/// SE20: the opened names are exactly the plan's (sorted, unique), each
/// passes the node's rule, and none repeats a name the job's env sets.
pub fn check_secret_names(p: &k2_node_proto::secret::Plain, plan: &[String], env: &[(String, String)]) -> Result<(), String> {
    let mut got = p.names();
    got.sort();
    let mut want = plan.to_vec();
    want.sort();
    want.dedup();
    if got != want {
        return Err(format!("the secret env names ({}) aren't the plan's ({})", got.join(", "), want.join(", ")));
    }
    for n in &got {
        if let Some(c) = k2_node_proto::secret::name_refusal(n) {
            return Err(format!("secret env name {n}: {c}"));
        }
        if env.iter().any(|(k, _)| k == n) {
            return Err(format!("secret env name {n} is also set by the job's env"));
        }
    }
    Ok(())
}

/// The bytes on the stdin pipe (SE21): `K2SE1\n` + the canonical payload.
/// At most this much of what systemd-run wrote before a refused start is
/// read (its own message is a line or two).
const START_STDERR_MAX: usize = 4096;

/// What a refused start adds to its error (which the job's log carries):
/// systemd-run's own lines from the job's stderr (`raw`), as `; systemd-run
/// said: <line> | <line>`, control characters out, at most 20 lines. When
/// the refusal says systemd-run ended early but it wrote nothing, the error
/// says that instead of pointing at a message that isn't there; any other
/// refusal with nothing on stderr adds nothing.
pub(crate) fn start_refusal_text(refusal: &str, raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(&raw[..raw.len().min(START_STDERR_MAX)]);
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.chars().filter(|c| !c.is_control() || *c == '\t').collect::<String>().trim().to_string())
        .filter(|l| !l.is_empty())
        .take(20)
        .collect();
    if !lines.is_empty() {
        format!("; systemd-run said: {}", lines.join(" | "))
    } else if refusal.contains("systemd-run ended") {
        "; systemd-run wrote nothing to stderr".to_string()
    } else {
        String::new()
    }
}

/// The start of a spool file, up to `max` bytes (a regular file: never
/// waits).
fn spool_head(f: &std::fs::File, max: usize) -> Vec<u8> {
    use std::os::unix::fs::FileExt;
    let mut buf = vec![0u8; max];
    let mut n = 0;
    while n < max {
        match f.read_at(&mut buf[n..], n as u64) {
            Ok(0) | Err(_) => break,
            Ok(k) => n += k,
        }
    }
    buf.truncate(n);
    buf
}

/// What is in a pipe now, up to `max` bytes, without waiting (a writer
/// still open somewhere can't hang the node).
fn pipe_now(r: std::io::PipeReader, max: usize) -> Vec<u8> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    let fd = r.as_raw_fd();
    // SAFETY: F_GETFL/F_SETFL on a valid fd we own.
    unsafe {
        let fl = libc::fcntl(fd, libc::F_GETFL);
        if fl < 0 || libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) < 0 {
            return Vec::new();
        }
    }
    let mut r = r;
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    while out.len() < max {
        match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(k) => out.extend_from_slice(&buf[..k]),
        }
    }
    out.truncate(max);
    out
}

fn secret_pipe_body(p: &k2_node_proto::secret::Plain) -> Result<Vec<u8>, String> {
    let mut values: Vec<(String, Vec<u8>)> = p.0.iter().map(|(k, v)| (k.clone(), v.as_bytes().to_vec())).collect();
    let json = k2_node_proto::secret::payload(&values);
    for (_, v) in &mut values {
        k2_redact::wipe(v);
    }
    let mut json = json.map_err(|c| format!("secret env: {c}"))?;
    let mut body = Vec::with_capacity(k2_node_proto::secret::PIPE_MAGIC.len() + json.len());
    body.extend_from_slice(k2_node_proto::secret::PIPE_MAGIC);
    body.extend_from_slice(&json);
    k2_redact::wipe(&mut json);
    Ok(body)
}

/// The test summary K2 derives, redacted (SE23): failing names, classes,
/// files and messages, and the node's notes. Artifacts are untouched.
pub fn redact_outputs(r: &k2_redact::Redactor, mut o: Outputs) -> Outputs {
    if let Some(t) = o.tests.as_mut() {
        for f in &mut t.failing {
            f.name = r.redact_str(&f.name);
            f.classname = f.classname.as_deref().map(|c| r.redact_str(c));
            f.file = f.file.as_deref().map(|c| r.redact_str(c));
            f.message = r.redact_str(&f.message);
        }
    }
    for n in &mut o.notes {
        *n = r.redact_str(n);
    }
    for v in o.tools_used.values_mut() {
        *v = r.redact_str(v);
    }
    o
}

/// The wait before ledger finish retry `n` (from 1): `base` doubling,
/// at most 5 minutes.
pub(super) fn finish_backoff(base: Duration, n: u32) -> Duration {
    base.saturating_mul(1u32 << (n.saturating_sub(1)).min(10)).min(Duration::from_secs(300))
}

/// Allocated bytes under `root` (V74), no link followed, at most
/// 2 million entries and 256 levels.
pub fn disk_usage(root: &Path) -> u64 {
    disk_usage_walk(root).0
}

/// [`disk_usage`], and whether the walk hit its caps (2 million entries
/// or 256 levels): then the bytes are a floor, not the size, and a tenant
/// whose root does that counts as over its share (security review B, F1:
/// data hidden below the caps went uncounted).
pub fn disk_usage_walk(root: &Path) -> (u64, bool) {
    disk_usage_walk_max(root, WALK_MAX_ENTRIES)
}

/// [`disk_usage_walk`] with its entry cap given (the slot code's, which
/// tests shrink).
pub(super) fn disk_usage_walk_max(root: &Path, max_entries: u64) -> (u64, bool) {
    use std::os::unix::fs::MetadataExt;
    let mut total = 0u64;
    let mut seen = 0u64;
    let mut capped = false;
    let mut stack = vec![(root.to_path_buf(), 0u32)];
    while let Some((p, depth)) = stack.pop() {
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        total = total.saturating_add(m.blocks() * 512);
        seen += 1;
        if seen > max_entries {
            capped = true;
            break;
        }
        if m.is_dir() {
            if depth >= WALK_MAX_DEPTH {
                capped = true;
                continue;
            }
            if let Ok(rd) = std::fs::read_dir(&p) {
                stack.extend(rd.flatten().map(|e| (e.path(), depth + 1)));
            }
        }
    }
    (total, capped)
}

pub(crate) const WALK_MAX_ENTRIES: u64 = 2_000_000;
pub(super) const WALK_MAX_DEPTH: u32 = 256;

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::cgroup::Cgroups;

    /// 0.46.14: a job that asked for no network says what it has (its own
    /// namespace, its dummy interfaces) and what fails.
    #[test]
    fn a_job_that_asked_for_no_network_says_so_and_names_its_dummies() {
        use k2_node_proto::jobnet::{Dummy, JobNet, JobNetMode};
        let plain = asked_network_line(&JobNet::none(), false);
        assert!(plain.starts_with("network: none (this job asked, --network none): a network namespace of its own, loopback only; no DNS"), "{plain}");
        assert!(
            plain.contains("--cache") && !plain.contains("Dummy"),
            "{plain}"
        );
        let sew = JobNet {
            mode: JobNetMode::None,
            dummies: vec![
                Dummy {
                    name: "sewlane0".into(),
                    addr: "10.254.254.1/32".into(),
                },
                Dummy {
                    name: "v6".into(),
                    addr: "fd00::1/128".into(),
                },
            ],
        };
        let line = asked_network_line(&sew, false);
        assert!(
            line.ends_with(
                ". Dummy interfaces, up: sewlane0 10.254.254.1/32, v6 fd00::1/128 (IPv4 default route via sewlane0, which leads nowhere: nothing leaves the namespace)"
            ),
            "{line}"
        );
        let mac = asked_network_line(&JobNet::none(), true);
        assert!(
            mac.contains("no remote IP")
                && mac.contains("Mac's own services")
                && !mac.contains("namespace"),
            "{mac}"
        );
    }

    /// A job that starts with less than full network says so in its log:
    /// which setting closed it and that downloads fail; full network says
    /// nothing.
    #[test]
    fn network_line_names_the_setting_and_what_fails() {
        let no = &MacNoLan::No;
        assert_eq!(network_line(Network::On, true, no), None);
        assert_eq!(network_line(Network::On, false, no), None);
        let mac = network_line(Network::None, false, &MacNoLan::AsNone("the node's owner set mac_no_lan = \"none\"".into())).unwrap();
        assert!(mac.starts_with("network: none: the node's owner set this server's share here to no-lan, and this Mac gives no-lan jobs no network (the node's owner set mac_no_lan = \"none\")"), "{mac}");
        assert!(mac.contains("no DNS") && mac.contains("crates.io") && mac.contains("--network on"), "{mac}");
        let share = network_line(Network::None, false, no).unwrap();
        assert!(share.starts_with("network: none: the node's owner keeps this server's jobs off the network here"), "{share}");
        let policy = network_line(Network::None, true, no).unwrap();
        assert!(policy.starts_with("network: none: this node's policy keeps jobs off the network") && policy.contains("policy.toml"), "{policy}");
        assert!(network_line(Network::NoLan, false, no).unwrap().starts_with("network: no-lan: this job reaches the internet but not the node's local network"));
        // prd-compute-mac-no-lan-v1 §5.6: the proxy's line, and its fallback.
        let proxy = network_line(Network::NoLan, false, &MacNoLan::Proxy(19883)).unwrap();
        assert!(proxy.starts_with("network: no-lan: this job reaches the internet over TCP through the node's proxy (HTTPS_PROXY=http://127.0.0.1:19883), not the node's local network. Loopback is open."), "{proxy}");
        assert!(proxy.contains("no DNS of its own") && proxy.contains("UDP and plain HTTP aren't carried") && proxy.contains("git over ssh") && proxy.ends_with("echo $K2_JOB_PROXY (set only behind this proxy)"), "{proxy}");
        let failed = network_line(Network::None, false, &MacNoLan::ProxyFailed("no free proxy port".into())).unwrap();
        assert!(failed.starts_with("network: none: the no-lan proxy couldn't start (no free proxy port), so this job has no network"), "{failed}");
    }

    /// 0.46.15, on a compute node: a refused start carries systemd-run's own lines (it
    /// exits before any unit exists, so nothing else has them); a refusal
    /// that blames systemd-run but has no lines says so; any other refusal
    /// adds nothing.
    #[test]
    fn a_refused_start_carries_systemd_runs_own_message() {
        let ended = "systemd-run ended before the job started (exit status: 1); its message is in the job's log";
        assert_eq!(
            start_refusal_text(ended, b"Failed to parse IP address prefix: localhost\n"),
            "; systemd-run said: Failed to parse IP address prefix: localhost"
        );
        assert_eq!(
            start_refusal_text(ended, b"\x1b[0;1;31mFailed to start transient service unit: Unit k2job-x.service has a bad unit file setting.\x1b[0m\n\n  second line\r\n"),
            "; systemd-run said: [0;1;31mFailed to start transient service unit: Unit k2job-x.service has a bad unit file setting.[0m | second line"
        );
        assert_eq!(start_refusal_text(ended, b""), "; systemd-run wrote nothing to stderr");
        assert_eq!(start_refusal_text("job_uid_unavailable: no free uid", b""), "");
        let many: Vec<u8> = (0..100).flat_map(|i| format!("line {i}\n").into_bytes()).collect();
        let t = start_refusal_text(ended, &many);
        assert!(t.ends_with("line 19") && !t.contains("line 20"), "{t}");
        let huge = vec![b'x'; START_STDERR_MAX * 4];
        assert!(start_refusal_text(ended, &huge).len() <= START_STDERR_MAX + 64);
        // The pipe read never waits on a writer that is still open.
        let (r, mut w) = std::io::pipe().unwrap();
        std::io::Write::write_all(&mut w, b"partial").unwrap();
        let t0 = std::time::Instant::now();
        assert_eq!(pipe_now(r, START_STDERR_MAX), b"partial");
        assert!(t0.elapsed() < Duration::from_secs(5), "pipe_now waited for the writer");
        drop(w);
    }

    /// 0.46.15, on a compute node (`--netns-dummy` jobs failed with "its message is in
    /// the job's log" and nothing there): a fake executor writes what
    /// systemd-run writes to the job's stderr fd and refuses the start, as
    /// root's does when systemd-run exits before the unit exists. The
    /// error, which the node writes into the job's log (`run_job`'s spawn
    /// failure: `sys(journal, e)`) and the receipt, carries that message:
    /// once through the stderr spool (every adoptable job) and once through
    /// the stderr pipe (a secret job).
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_systemd_run_refusal_puts_its_stderr_in_the_jobs_log() {
        use crate::admin::exec::LocalResponse;
        use crate::admin::jobs::JobAnswer;
        const SAID: &str = "Failed to parse IP address prefix: localhost";
        let d = crate::util::temp_dir("start-stderr");
        let sock = crate::admin::server::short_sock(&d);
        let _ = std::fs::remove_file(&sock);
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || {
            use crate::admin::exec::LocalRequest;
            use crate::admin::jobs::JobOp;
            loop {
                let Ok((mut s, _)) = l.accept() else { return };
                let Ok(h) = crate::admin::server::read_frame(&mut s, 1 << 20) else { continue };
                let req = serde_json::from_slice::<LocalRequest>(&h).unwrap_or(LocalRequest::Status);
                let answer = match req {
                    LocalRequest::Job { job: JobOp::Start(_) } => {
                        // systemd-run's stderr is the job's: it writes its
                        // complaint there and ends; root drops the fds.
                        let fds = crate::admin::fdpass::recv_fds(&s).expect("the start's fds");
                        assert!(fds.len() >= 2, "stdout and stderr");
                        let mut err = std::fs::File::from(fds.into_iter().nth(1).unwrap());
                        std::io::Write::write_all(&mut err, format!("{SAID}\n").as_bytes()).unwrap();
                        drop(err);
                        JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new(
                            "failed",
                            "systemd-run ended before the job started (exit status: 1); its message is in the job's log",
                        ))
                    }
                    LocalRequest::Job { job: JobOp::KeyTaint { .. } } => JobAnswer::KeyTaint { tainted: false },
                    LocalRequest::Job { job: JobOp::Release { .. } } => JobAnswer::Done { detail: serde_json::json!({}) },
                    _ => JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new("not_configured", "the test executor only refuses starts")),
                };
                let _ = crate::admin::server::write_frame(&mut s, &serde_json::to_vec(&LocalResponse::Job(answer)).unwrap());
            }
        });
        let layout = crate::paths::Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        let mut o = super::super::NodeOptions::new(layout);
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.wall = Some(Wall::JobUser { user: "k2job".into() });
        o.exec_stdin = Some(true);
        o.admin_socket = sock.clone();
        o.cancel_grace = Duration::from_millis(100);
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: false });
        let n = Node::open(o).await.unwrap();
        let t = n.owner();
        let mut a = crate::ledger::tests::assign("nd", 1);
        a.plan.network = Some(k2_node_proto::jobnet::JobNet {
            mode: k2_node_proto::jobnet::JobNetMode::None,
            dummies: vec![k2_node_proto::jobnet::Dummy { name: "sewlane0".into(), addr: "10.254.254.1/32".into() }],
        });
        let dirs = JobDirs::new(d.join("job"));
        dirs.create().unwrap();
        let want = format!("; systemd-run said: {SAID}");

        // Spooled output (an adoptable job): the message is in the stderr
        // spool, which nothing tails once the start failed.
        let sp = d.join("spool");
        let o_ = spool::create(&sp, "nd-g1", "out").unwrap();
        let e_ = spool::create(&sp, "nd-g1", "err").unwrap();
        let r = n.start_unit(&t, &a, &dirs, &dirs.root, false, &[], vec![], Network::None, 1 << 30, None, Some((o_.writer, e_.writer)), Some(&e_.reader), false).await;
        let e = r.err().expect("the start is refused");
        assert!(e.starts_with("the job wall refused to start it: failed: systemd-run ended before the job started"), "{e}");
        assert!(e.ends_with(&want), "systemd-run's message isn't in the error the job's log gets: {e}");

        // A secret job's pipes: the message is in the stderr pipe.
        let mut a2 = a.clone();
        a2.plan.secret_env = vec!["K2T_SECRET".into()];
        let secrets = k2_node_proto::secret::Plain(vec![("K2T_SECRET".into(), "k2test-secret-start-stderr".into())]);
        let r = n.start_unit(&t, &a2, &dirs, &dirs.root, false, &[], vec![], Network::None, 1 << 30, Some(&secrets), None, None, false).await;
        let e = r.err().expect("the start is refused");
        assert!(e.ends_with(&want), "systemd-run's message isn't in the error the job's log gets: {e}");
        assert!(!e.contains("k2test-secret"), "{e}");
        let _ = std::fs::remove_file(&sock);
    }

    /// M8.2 (11-07 review): a secret job asked to run as a uid of its own,
    /// on an executor that starts the unit without one (an older or
    /// tampered executor): the unit's stdin closes empty, so no secret
    /// reaches a job running as the slot's shared user; the node stops the
    /// unit and fails the start. A fake executor on a real socket holds the
    /// stdin pipe's read end, as root's would.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_executor_that_ignores_the_uid_ask_gets_no_secret() {
        use crate::admin::exec::LocalResponse;
        use crate::admin::jobs::JobAnswer;
        let d = crate::util::temp_dir("m8-stdin");
        let sock = crate::admin::server::short_sock(&d);
        let _ = std::fs::remove_file(&sock);
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<u8>, String>>();
        std::thread::spawn(move || {
            use crate::admin::exec::LocalRequest;
            use crate::admin::jobs::JobOp;
            let r = (|| -> Result<Vec<u8>, String> {
                let mut stdin = None;
                loop {
                    let (mut s, _) = l.accept().map_err(|e| e.to_string())?;
                    let Ok(h) = crate::admin::server::read_frame(&mut s, 1 << 20) else { continue };
                    let req = match serde_json::from_slice::<LocalRequest>(&h) {
                        Ok(r) => r,
                        // Anything else the node asks: a refusal, and on.
                        Err(_) => LocalRequest::Status,
                    };
                    let answer = match req {
                        // The start: stdout, stderr and the stdin pipe's
                        // read end; started without a uid of its own.
                        LocalRequest::Job { job: JobOp::Start(_) } => {
                            let fds = crate::admin::fdpass::recv_fds(&s).map_err(|e| e.to_string())?;
                            if fds.len() != 3 {
                                return Err(format!("a secret start carries 3 fds, got {}", fds.len()));
                            }
                            stdin = fds.into_iter().nth(2);
                            JobAnswer::Started { unit: "k2job-sj-g1.service".into(), uid_index: None, gpu: None, netns: None }
                        }
                        // The node's open asks root for its key's taint mark.
                        LocalRequest::Job { job: JobOp::KeyTaint { .. } } => JobAnswer::KeyTaint { tainted: false },
                        // The node's release of the unit: then read what
                        // reached the unit's stdin.
                        LocalRequest::Job { job: JobOp::Release { .. } } => {
                            let done = serde_json::to_vec(&LocalResponse::Job(JobAnswer::Done { detail: serde_json::json!({}) })).unwrap();
                            crate::admin::server::write_frame(&mut s, &done)?;
                            // A release before the start: the node's own
                            // housekeeping at open, not this job's.
                            let Some(fd) = stdin.take() else { continue };
                            let mut got = Vec::new();
                            std::io::Read::read_to_end(&mut std::fs::File::from(fd), &mut got).map_err(|e| e.to_string())?;
                            return Ok(got);
                        }
                        _ => JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new("not_configured", "the test executor only starts and releases")),
                    };
                    // A closed connection on the node's side ends nothing here.
                    let _ = crate::admin::server::write_frame(&mut s, &serde_json::to_vec(&LocalResponse::Job(answer)).unwrap());
                }
            })();
            let _ = tx.send(r);
        });
        let layout = crate::paths::Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        let mut o = super::super::NodeOptions::new(layout);
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.wall = Some(Wall::JobUser { user: "k2job".into() });
        o.exec_stdin = Some(true);
        o.exec_job_uid = Some(true);
        o.admin_socket = sock.clone();
        o.cancel_grace = Duration::from_millis(100);
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: false });
        let n = Node::open(o).await.unwrap();
        let t = n.owner();
        let mut a = crate::ledger::tests::assign("sj", 1);
        a.plan.secret_env = vec!["K2T_SECRET".into()];
        let dirs = JobDirs::new(d.join("job"));
        dirs.create().unwrap();
        let secrets = k2_node_proto::secret::Plain(vec![("K2T_SECRET".into(), "k2test-secret-M8-value".into())]);
        let r = n.start_unit(&t, &a, &dirs, &dirs.root, false, &[], vec![], Network::On, 1 << 30, Some(&secrets), None, None, true).await;
        let e = r.err().expect("the start fails");
        assert!(e.contains(crate::admin::jobpool::JOB_UID_UNAVAILABLE), "{e} (the fake executor: {:?})", rx.try_recv());
        let got = rx.recv_timeout(Duration::from_secs(20)).expect("the fake executor answered").expect("the fake executor ran");
        assert!(got.is_empty(), "the unit's stdin got {} bytes: a secret reached a job without its own uid", got.len());
        let _ = std::fs::remove_file(&sock);
    }

    /// GPU jobs S6: a running GPU job whose own GPU memory (the fake
    /// executor's `gpu_usage` feed: 1G, then 3G) goes over its `--gpu-mem
    /// 2G` by more than 10% is stopped through the executor and ends
    /// `failed/gpu_mem_cap` with both numbers; the feed is only asked
    /// because `Ready` said `gpu_usage`.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_gpu_job_over_its_gpu_mem_is_stopped_as_gpu_mem_cap() {
        use crate::admin::exec::{LocalRequest, LocalResponse};
        use crate::admin::jobs::{JobAnswer, JobOp, UnitStatus};
        let d = crate::util::temp_dir("s6-gpu-mem");
        let sock = crate::admin::server::short_sock(&d);
        let _ = std::fs::remove_file(&sock);
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let (tx, rx) = std::sync::mpsc::channel::<Vec<String>>();
        std::thread::spawn(move || {
            let mut seen: Vec<String> = Vec::new();
            let (mut stopped, mut usage_calls) = (false, 0u32);
            loop {
                let Ok((mut s, _)) = l.accept() else { break };
                let Ok(h) = crate::admin::server::read_frame(&mut s, 1 << 20) else { continue };
                let answer = match serde_json::from_slice::<LocalRequest>(&h) {
                    Ok(LocalRequest::Job { job: JobOp::Status { .. } }) => {
                        seen.push("status".into());
                        let (active, sub) = if stopped { ("failed", "failed") } else { ("active", "running") };
                        JobAnswer::Status(UnitStatus { loaded: true, active_state: active.into(), sub_state: sub.into(), result: if stopped { "signal".into() } else { String::new() }, main_code: if stopped { 2 } else { 0 }, main_status: if stopped { 15 } else { 0 }, ..Default::default() })
                    }
                    Ok(LocalRequest::Job { job: JobOp::GpuUsage { unit } }) => {
                        usage_calls += 1;
                        seen.push(format!("gpu_usage {unit}"));
                        let bytes = if usage_calls < 3 { 1u64 << 30 } else { 3u64 << 30 };
                        JobAnswer::GpuUsage(k2_node_proto::gpu::GpuMemUsage { bytes, gtt_bytes: bytes, clients: 1, pids: 2, ..Default::default() })
                    }
                    Ok(LocalRequest::Job { job: JobOp::Stop { unit } }) => {
                        stopped = true;
                        seen.push(format!("stop {unit}"));
                        JobAnswer::Done { detail: serde_json::json!({}) }
                    }
                    Ok(LocalRequest::Job { job: JobOp::Release { unit } }) => {
                        seen.push(format!("release {unit}"));
                        JobAnswer::Done { detail: serde_json::json!({}) }
                    }
                    _ => JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new("not_configured", "the test executor answers status, gpu_usage, stop, release")),
                };
                let _ = crate::admin::server::write_frame(&mut s, &serde_json::to_vec(&LocalResponse::Job(answer)).unwrap());
                if seen.iter().any(|x| x.starts_with("release")) && stopped {
                    let _ = tx.send(seen.clone());
                }
            }
        });
        let layout = crate::paths::Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        let mut o = super::super::NodeOptions::new(layout);
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.wall = Some(Wall::JobUser { user: "k2job".into() });
        o.exec_stdin = Some(true);
        o.exec_gpus = Some(vec![crate::admin::gpu::ReadyGpu { pci: "0000:c4:00.0".into(), vendor: "amd".into(), render: "renderD128".into(), servers: vec!["owner".into()] }]);
        o.exec_gpu_usage = Some(true);
        o.admin_socket = sock.clone();
        o.cancel_grace = Duration::from_millis(100);
        o.rss_every = Duration::from_millis(50);
        o.unit_poll = Duration::from_millis(50);
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: false });
        let n = Node::open(o).await.unwrap();
        let t = n.owner();
        let mut a = crate::ledger::tests::assign("gm", 1);
        a.plan.gpu = Some(k2_node_proto::gpu::GpuAsk::one(k2_node_proto::gpu::GpuVendor::Any));
        a.plan.gpu_mem = Some(2 << 30);
        a.plan.limits.max_secs = 120;
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.gpu_mem_cap(&a.plan), Some(2 << 30), "the budget it asked for");
        t.ledger.lock().unwrap().insert(&a, n.opts.clock.as_ref()).unwrap();
        let dirs = JobDirs::new(d.join("job"));
        dirs.create().unwrap();
        let jp = t.paths.journal("gm", 1);
        std::fs::create_dir_all(jp.parent().unwrap()).unwrap();
        let journal = JournalWriter::create(&jp, 1 << 20).unwrap();
        let live = Live {
            cwd: dirs.root.clone(),
            target: dirs.root.clone(),
            dirs,
            src_ran: None,
            lease: None,
            proc: Proc::Unit { unit: "k2job-gm-g1.service".into(), last: None, cg: None, rc: None },
            outs: Vec::new(),
            journal,
            redactor: None,
            mem_limit: 1 << 30,
            easy: false,
            tools_used: Default::default(),
            deadline: std::time::Instant::now() + Duration::from_secs(60),
            facts: None,
            preset: None,
            preset_detail: None,
            adopted: false,
            gpu: None,
            host_start: None,
            egress: None,
        };
        let (_stop_tx, stop_rx) = watch::channel(None);
        tokio::time::timeout(Duration::from_secs(60), n.clone().supervise(t.clone(), a.clone(), live, stop_rx)).await.expect("supervise ended within a minute");
        let row = t.ledger.lock().unwrap().get("gm", 1).unwrap().expect("its ledger row");
        assert_eq!((row.state, row.reason.as_deref()), (JobState::Failed, Some(k2_node_proto::gpu::codes::GPU_MEM_CAP)), "{row:?}");
        let detail = row.detail.clone().unwrap_or_default();
        assert!(detail.contains("3.0G") && detail.contains("--gpu-mem is 2.0G"), "{detail}");
        let seen = rx.recv_timeout(Duration::from_secs(20)).expect("the fake executor saw the release");
        let usage = seen.iter().filter(|x| x.starts_with("gpu_usage k2job-gm-g1.service")).count();
        assert!(usage >= 3, "read until it went over: {seen:?}");
        let stop_at = seen.iter().position(|x| x == "stop k2job-gm-g1.service").expect("stopped through the executor");
        assert!(seen[..stop_at].iter().filter(|x| x.starts_with("gpu_usage")).count() >= 3, "{seen:?}");
        let _ = std::fs::remove_file(&sock);
    }

    /// The job whose ledger finish fails [`FINISH_FAILS`] more times.
    pub const FINISH_FAILS_JOB: &str = "finish-fails";
    pub static FINISH_FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// V74: a `team` tenant over its disk budget has its running job
    /// stopped as a result (`failed / tenant_disk_full`); an `own` tenant
    /// over budget and a team tenant under it are left alone. The budget
    /// is scaled down here (1 "GB" = 4 KiB) so a small file crosses it.
    #[tokio::test]
    async fn the_team_disk_scan_stops_an_over_budget_tenants_job() {
        use k2_node_proto::share::{Network, ServersFile, ShareLimits};
        let d = crate::util::temp_dir("disk-scan");
        let layout = crate::paths::Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        let mut f = ServersFile::new(&"a".repeat(64), "o", ShareLimits::owner(2, 8, 16, 100, Network::On), 8, 1, "local:t");
        for (slot, trust) in [(1u8, Trust::Team), (2, Trust::Own), (3, Trust::Team)] {
            let mut e = f.servers[0].clone();
            e.slot = slot;
            e.label = format!("s{slot}");
            e.fp_prefix = format!("{:016x}", slot);
            e.trust = trust;
            e.set_limits(&ShareLimits::new_server(trust, false));
            e.disk_gb = 1;
            f.servers.push(e);
        }
        std::fs::write(layout.config.join(k2_node_proto::share::SERVERS_FILE), toml::to_string(&f).unwrap()).unwrap();
        std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\ndisk_floor_gb = 0\nmax_parallel = 4\n").unwrap();
        let pin = |id: &str| crate::identity::Pin {
            controller_fp: "c".repeat(64),
            controller_public_key_pem: String::new(),
            routes: vec![],
            node_id: id.into(),
            name: "n".into(),
            enrolled_at: 1,
            sas: String::new(),
            revoked: false,
            revoked_reason: None,
            labels: Default::default(),
            confirmed: true,
        };
        for slot in [1u8, 2, 3] {
            layout.tenant(slot).ensure_state().unwrap();
            crate::identity::write_pin(&layout.tenant(slot).pin(), &pin("node-b")).unwrap();
        }
        let mut o = super::super::NodeOptions::new(layout.clone());
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.cancel_grace = Duration::from_millis(200);
        o.wall = Some(Wall::None { why: "t".into() });
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
        let n = Node::open(o).await.unwrap();
        let mut tens = Vec::new();
        for s in [1u8, 2, 3] {
            tens.push(n.add_tenant(s).await.unwrap());
        }
        // Approved, protocol 3, a session stand-in each (as S1 sets up).
        let mut sessions = Vec::new();
        for s in [0u8, 1, 2, 3] {
            let limits = ShareLimits { max_running: 2, ..ShareLimits::new_server(Trust::Own, false) };
            n.fairq.set_share(s, Some(crate::fairq::ShareInfo { label: format!("s{s}"), limits, status: k2_node_proto::share::ServerStatus::Active }));
            n.fairq.set_protocol(s, Some(3));
        }
        for t in &tens {
            let (tx, rx) = tokio::sync::mpsc::channel(256);
            t.hub.attach(tx);
            sessions.push(rx);
        }
        // Slots 1 (team) and 2 (own) hold 4 MiB; slot 3 (team) only its
        // folders. The test budget is 1 MiB a "GB": far above a job's
        // folders (Linux counts 4 KiB per directory, APFS nothing; at 4 KiB
        // a GB slot 3's started job alone was over on Linux), far below
        // the 4 MiB.
        for s in [1u8, 2] {
            let p = layout.tenant(s).cache().join("big");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![7u8; 4 << 20]).unwrap();
        }
        let budget = |gb: u32| u64::from(gb) << 20;
        assert!(n.tenant_disk_bytes(&tens[0]) >= 4 << 20);
        assert!(n.tenant_over_disk_with(&tens[0], budget) && n.tenant_over_disk_with(&tens[1], budget));
        assert!(!n.tenant_over_disk_with(&tens[2], budget), "slot 3 is under");
        assert!(!n.tenant_over_disk(&tens[0]), "40 real GB is far away");
        assert!(!n.tenant_wall_on().await, "an unwalled node never offers tenant-wall");
        let job = |t: &Arc<Tenant>| {
            let mut a = crate::ledger::tests::assign("j", 1);
            a.plan.node_id = "node-b".into();
            a.plan.argv = vec!["/bin/sleep".into(), "30".into()];
            a.fence.plan_digest = a.plan.digest().unwrap();
            assert_eq!(n.on_assign(t, a), Some(("j".into(), 1)));
        };
        for t in &tens {
            job(t);
        }
        n.fairq.tick(&n);
        assert_eq!(n.running_by_tenant().len(), 3, "all three started: {:?}", n.running_by_tenant());
        tokio::time::sleep(Duration::from_millis(300)).await;
        let stopped = n.team_disk_scan_with(budget);
        assert_eq!(stopped, vec![(1u8, "j".to_string())], "only the over-budget team tenant's job");
        let t0 = std::time::Instant::now();
        let row = loop {
            let r = tens[0].ledger.lock().unwrap().get("j", 1).unwrap().unwrap();
            if r.state.is_terminal() {
                break r;
            }
            assert!(t0.elapsed() < Duration::from_secs(20));
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert_eq!((row.state, row.reason.as_deref()), (JobState::Failed, Some(codes::TENANT_DISK_FULL)));
        // The failure says how big the share is, and what happened.
        let detail = row.detail.as_deref().expect("a detail");
        assert!(detail.contains("disk share on the node is 1.0 GiB") && detail.contains("nothing was evicted"), "{detail}");
        for t in &tens[1..] {
            assert!(!t.ledger.lock().unwrap().get("j", 1).unwrap().unwrap().state.is_terminal(), "slot {} untouched", t.slot);
        }
        n.stop_all(JobState::Cancelled, "test_over");
    }

    /// V24 on an unwalled Linux node: the job's delegated cgroup leaf
    /// counts an OOM kill in `memory.events`, and that's `mem_cap`.
    #[tokio::test]
    async fn a_leaf_oom_kill_reads_as_oom() {
        let root = crate::util::temp_dir("leaf-oom");
        let unit = root.join("system.slice/k2-node.service");
        std::fs::create_dir_all(&unit).unwrap();
        std::fs::write(unit.join("cgroup.subtree_control"), "").unwrap();
        let cg = Cgroups::setup(&root, "/system.slice/k2-node.service", 1).unwrap();
        let leaf = cg.create_leaf("j-g1", None, None, Some(1 << 20)).unwrap();
        let child = tokio::process::Command::new("/usr/bin/true").spawn().unwrap();
        std::fs::write(leaf.dir.join("memory.events"), "low 0\nhigh 0\nmax 3\noom 1\noom_kill 0\n").unwrap();
        let p = Proc::Local { child, pgid: 0, leaf: Some(leaf), start: None };
        assert!(!p.oom(), "oom without a kill isn't a kill");
        let Proc::Local { leaf: Some(l), .. } = &p else { unreachable!() };
        std::fs::write(l.dir.join("memory.events"), "low 0\nhigh 0\nmax 9\noom 2\noom_kill 1\n").unwrap();
        assert!(p.oom());
        assert!(!p.needs_rss_sampler(), "a leaf has a hard memory.max");
        let unit = Proc::Unit {
            unit: "k2job-j-g1.service".into(),
            last: Some(crate::admin::jobs::parse_show("LoadState=loaded\nActiveState=failed\nResult=oom-kill\n")),
            cg: None,
            rc: None,
        };
        assert!(unit.oom() && unit.pgid() == 0 && !unit.needs_rss_sampler());
        // CE-14: a unit's usage is read from its cgroup once the executor
        // said it; a leaf's from the leaf; a plain group from ps.
        assert_eq!(unit.usage_source(), crate::jobstat::Source::None);
        let with_cg = Proc::Unit { unit: "u".into(), last: None, cg: Some("/sys/fs/cgroup/system.slice/u".into()), rc: None };
        assert_eq!(with_cg.usage_source(), crate::jobstat::Source::Cgroup("/sys/fs/cgroup/system.slice/u".into()));
        assert_eq!(p.usage_source(), crate::jobstat::Source::Cgroup(l.dir.clone()));
        let s = crate::admin::jobs::parse_show("LoadState=loaded\nControlGroup=/system.slice/k2job-j-g1.service\n");
        assert_eq!(s.control_group.as_deref(), Some("/system.slice/k2job-j-g1.service"));
        assert_eq!(crate::admin::jobs::parse_show("ControlGroup=/a/../b\n").control_group, None, "never a path out");
        assert_eq!(crate::admin::jobs::parse_show("ControlGroup=\n").control_group, None);
        assert!(mem_cap_detail(64 << 20).contains("64 MiB") && mem_cap_detail(64 << 20).contains("--mem"));
        // CE-14: a mem_cap end names the peak beside the limit.
        let d = mem_cap_detail_used(24 << 30, Some((25 << 30) + (3 << 30) / 10));
        assert!(d.ends_with("(used 25.3G of 24.0G at its peak)"), "{d}");
        assert_eq!(mem_cap_detail_used(1 << 30, None), mem_cap_detail(1 << 30));
    }

    /// Line-atomic logs: whole lines pass, a partial line waits for its
    /// newline (or the size cap), nothing is lost or reordered.
    #[test]
    fn line_buffer_passes_whole_lines_only() {
        let mut b = LineBuf::default();
        assert_eq!(b.push(b"{\"a\":"), b"");
        assert!(b.pending());
        assert_eq!(b.push(b"1}\n{\"b\""), b"{\"a\":1}\n");
        assert_eq!(b.push(b":2}\nx\ny"), b"{\"b\":2}\nx\n");
        assert_eq!(b.take_all(), b"y");
        assert!(!b.pending());
        let big = vec![b'z'; LINE_MAX + 1];
        assert_eq!(b.push(&big).len(), LINE_MAX + 1, "an endless line still goes, at the cap");
        assert_eq!(b.push(b"\n"), b"\n");
    }

    /// 0.46.13: the start stamp's verdict goes into the job's env, node-set
    /// (an earlier pair is replaced), the why only when not quiet.
    #[test]
    fn quiet_env_goes_into_the_job_env() {
        use k2_node_proto::results::HostSample;
        let quiet = HostSample { load1_milli: 100, cpus: 8, quiet: Some(true), ..Default::default() };
        let env = with_quiet_env(vec![("K2_QUIET_HOST_WHY".into(), "stale".into()), ("A".into(), "1".into())], &quiet);
        assert_eq!(env, vec![("A".to_string(), "1".to_string()), ("K2_QUIET_HOST".to_string(), "yes".to_string())]);
        let loud = HostSample { other_jobs: 3, quiet: Some(false), ..quiet };
        let env = with_quiet_env(vec![("K2_QUIET_HOST".into(), "yes".into())], &loud);
        let why = format!("3 other {} jobs", k2_brand::PRODUCT_NAME);
        assert_eq!(env, vec![("K2_QUIET_HOST".to_string(), "no".to_string()), ("K2_QUIET_HOST_WHY".to_string(), why.clone())]);
        assert!(crate::jobstat::host_line("start", &loud).ends_with(&format!(", quiet host: no ({why})")));
    }

    /// CE-15 + ports: the hints fill only what the plan's env doesn't set;
    /// `K2_JOB_CPUS` and the port pair are the node's alone.
    #[test]
    fn job_hints_fill_only_unset_names() {
        let mut plan_env = std::collections::BTreeMap::new();
        plan_env.insert("CARGO_BUILD_JOBS".to_string(), "2".to_string());
        let base = vec![("CARGO_BUILD_JOBS".to_string(), "2".to_string()), ("PATH".to_string(), "/bin".to_string())];
        let env = with_job_hints(base, &plan_env, 4, None, Some(3));
        let get = |k: &str| env.iter().filter(|(ek, _)| ek == k).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
        assert_eq!(get("CARGO_BUILD_JOBS"), vec!["2"], "the caller's --env wins");
        for k in ["RUST_TEST_THREADS", "NEXTEST_TEST_THREADS", "OMP_NUM_THREADS", "K2_JOB_CPUS"] {
            assert_eq!(get(k), vec!["4"], "{k}");
        }
        assert_eq!((get("K2_JOB_PORT_BASE"), get("K2_JOB_PORT_COUNT")), (vec!["20300"], vec!["100"]));
        let none = with_job_hints(vec![], &Default::default(), 0, None, None);
        assert!(none.iter().any(|(k, v)| k == "K2_JOB_CPUS" && v == "1") && !none.iter().any(|(k, _)| k == "K2_JOB_PORT_BASE"));
        assert!(!env.iter().chain(none.iter()).any(|(k, _)| k == "K2_JOB_CPUS_MAX"), "an older server's job never gets it");
        // R2 (protocol 10): the burst as K2_JOB_CPUS_MAX; the hints stay 4.
        let burst = with_job_hints(vec![("K2_JOB_CPUS_MAX".into(), "99".into())], &Default::default(), 4, Some(8), None);
        let get = |k: &str| burst.iter().filter(|(ek, _)| ek == k).map(|(_, v)| v.as_str()).collect::<Vec<_>>();
        assert_eq!((get("K2_JOB_CPUS"), get("K2_JOB_CPUS_MAX"), get("RUST_TEST_THREADS")), (vec!["4"], vec!["8"], vec!["4"]));
        // 0.47.6: a job that sets no CARGO_BUILD_JOBS gets none (cargo's
        // own default), never the node's CPU count over its scripts'.
        assert!(get("CARGO_BUILD_JOBS").is_empty(), "{burst:?}");
        assert!(!none.iter().any(|(k, _)| k == "CARGO_BUILD_JOBS"), "{none:?}");
        // The pool stays below Linux's ephemeral ports.
        let last = u32::from(k2_node_proto::env::JOB_PORT_FIRST) + u32::from(k2_node_proto::env::JOB_PORT_BLOCKS) * u32::from(k2_node_proto::env::JOB_PORT_BLOCK);
        assert!(last <= 32768, "{last}");
        assert_eq!(stall_warn_at(30 * 60 * 1000), 25 * 60 * 1000);
        assert_eq!(stall_warn_at(4 * 60 * 1000), 2 * 60 * 1000);
        assert_eq!(stall_warn_at(1000), 500);
        assert_eq!(human_secs(40), "40s");
        assert_eq!(human_secs(35 * 60), "35m");
        assert_eq!(human_secs(2 * 3600 + 5 * 60), "2h05m");
    }
}
