//! The disk guard: a node running Rust builds never fills its disk.
//!
//! K2 Web's numbers (0.46.2 minis, 2026-10-21): an ended job's dir kept
//! its job-private `target` (155–165 GB each, `jobs/` 213–273 GB a node),
//! the one warm `target-1` grew to ~160 GB, the floor was checked only
//! when a job started, and a job that died on a full disk stayed
//! `running` (its ledger finish failed for want of space). So:
//!
//! - **Job end** ([`Node::strip_job_dir`]): the big parts of an ended
//!   job's dir go at once (`target`, `src`, `cache`, `tmp`, `dirty`);
//!   `home` and the owner's `log` stay for the janitor (24 h).
//! - **Warm slots** are capped ([`warm_cap`]: half the policy's
//!   `disk_budget_bytes`, all slots together). A compute node once kept
//!   one slot at 260 GiB under a 100 GiB cap, because the cap was only
//!   checked when a job ended. The cap holds at three points now:
//!   - **Job start** ([`Node::fit_leased_slot`]): a slot over the cap is
//!     never handed to a job. The slot the job leased goes first when it
//!     alone is over (the job builds cold), then idle slots until all
//!     together fit; if they still don't (the rest is held by running
//!     jobs), the leased slot goes too. Then the headroom rule: a job may
//!     grow the slot by as much as its last 4 jobs did, and at least a
//!     quarter of the budget ([`expected_growth`]); when the slot's size
//!     plus that would pass [`HEADROOM_PERCENT`] of the budget, the slot
//!     goes too and the job builds cold. (A job that began with
//!     `cargo update` once grew a slot under the cap past the whole
//!     budget in one run, and was stopped.)
//!   - **While a job runs** ([`Node::busy_slot_pass`], every `disk_poll`
//!     with the guard pass): a held slot is measured too. Past the whole
//!     disk budget (a hard ceiling: one slot never takes everything the
//!     owner granted) its job stops, `failed / disk_budget`
//!     ([`DISK_BUDGET`]; the detail names the budget and the size), and
//!     the slot is evicted when the job ends. Between the cap and the
//!     budget the job runs on and the slot is evicted when it ends. The
//!     first walk at [`NEAR_BUDGET_PERCENT`] of the budget or more puts one
//!     `[k2-node] disk warning` line in the job's own log (its runner
//!     writes it, [`Node::take_disk_warning`]), so a build sees it coming
//!     before it stops. When the slot started big (left by earlier jobs:
//!     `start_bytes` > 0) and this job's own growth stayed under the
//!     budget ([`inherited_slot`]), a cold build would have fit: the end
//!     carries `Outputs.disk_budget_inherited` (protocol 12 servers only;
//!     never for a `--cold-slot` job) and K2 retries it once on a clean
//!     slot. The stop itself stays at the budget.
//!   - **Job end** ([`Node::after_slot_use`]): a slot over the cap is
//!     evicted (no second walk when the run already measured it over),
//!     then idle slots least recently used first.
//!
//!   Measuring a big slot is a walk of its tree (the V74 walk, at most
//!   2 million entries). A walk that stops at that cap counts only part
//!   of the slot, so the slot counts as over the cap: evicted at job
//!   start and at job end (the stop at the budget still compares the
//!   bytes counted). A held slot is walked again after 20 times its
//!   last walk took (at least 60 s, at most 10 min: at most 5% of one
//!   thread), and sooner when free disk has dropped since by more than
//!   the slot's room left under the budget. Each slot has a node-only
//!   `.target-<n>.k2meta` beside it ([`SlotMeta`]): the server's slot,
//!   the workspace and job that last used it, when, and its size as
//!   measured when that job ended (after a restart it stands in for a
//!   walk of an idle slot). Beside it too, `.target-<n>.growth`: how
//!   much each of the slot's last 4 jobs grew it (its size at the end,
//!   or the most a walk saw while it ran if more, less its size at the
//!   start). Unlike the meta it outlives every eviction of the slot (a
//!   job that grew its slot past the cap is the one to remember), and
//!   it is never a slot itself.
//!   Sizes in the node's log are GiB, like the budget.
//! - **The guard pass** ([`Node::disk_guard_pass`], every `disk_poll`):
//!   under the floor plus [`RECLAIM_MARGIN`] it reclaims (leftover
//!   evictions, ended job dirs, idle warm slots oldest first, then idle
//!   job caches least recently used first); still under
//!   the floor, it stops the newest running job (`failed / disk_low`).
//!   Admission already refuses under the floor (`disk_low`).
//! - **A server's own disk share** ([`Node::tenant_share_pass`], every 60 s
//!   with the tenant wall pass): over its share, a server first loses its
//!   own ended job dirs, then its own idle warm slots and job caches,
//!   coldest first, and only as many as bring it back under. If even all
//!   of them couldn't, none go: a job that is itself over the share gets
//!   nothing from a cold rebuild later. Nothing a running job holds, and
//!   nothing of another server's, is ever touched.
//! - **Finish retries** (run.rs): a ledger finish that fails is retried
//!   after the job's dir is stripped, so a job never stays `running`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use k2_brand::PRODUCT_NAME;
use k2_node_proto::frames::JobState;
use k2_node_proto::refusal;
use k2_node_proto::share::Slot;
use serde::{Deserialize, Serialize};

use super::{Node, StopReason, Tenant};
use crate::slots::Lease;
use crate::sync::Git;
use crate::wall::Wall;

/// What of an ended job's dir stays until the janitor: the job's own
/// `home` (small; what it wrote for itself) and the owner's journal.
pub const JOB_END_KEEP: &[&str] = &["home", "log"];
/// Under disk pressure only the journal stays (it may not be shipped yet).
pub const PRESSURE_KEEP: &[&str] = &["log"];
/// Reclaim starts this far above the floor, so jobs aren't stopped first.
pub const RECLAIM_MARGIN: u64 = 10 << 30;
/// An evicted slot is renamed to `.evicted-…` under the slot lock and
/// deleted outside it; a leftover one (a crash mid-delete) goes next pass.
const EVICTED_PREFIX: &str = ".evicted-";

/// A warm slot's last measured size and use (node clock).
#[derive(Debug, Clone, Copy, Default)]
pub struct SlotUse {
    pub bytes: u64,
    pub used_at: i64,
    /// The walk stopped at its entry cap: `bytes` is a floor, and the
    /// slot counts as over the warm cap.
    pub capped: bool,
}

/// All warm target slots together may hold at most half the disk budget.
pub fn warm_cap(policy: &crate::config::Policy) -> u64 {
    policy.disk_budget_bytes / 2
}

/// At job start a slot goes when its size plus the growth expected of
/// a job would pass this much of the node's disk budget.
pub const HEADROOM_PERCENT: u64 = 90;
/// How many of a slot's last jobs' growths it keeps.
pub const GROWTH_KEPT: usize = 4;

/// What a job may add to a slot: the most its last jobs did, and at
/// least a quarter of the budget.
pub fn expected_growth(growth: &[u64], budget: u64) -> u64 {
    growth.iter().copied().max().unwrap_or(0).max(budget / 4)
}

/// Would `bytes` plus `expected` pass [`HEADROOM_PERCENT`] of `budget`?
pub fn past_headroom(bytes: u64, expected: u64, budget: u64) -> bool {
    budget > 0 && (bytes as u128 + expected as u128) * 100 > (budget as u128) * (HEADROOM_PERCENT as u128)
}

/// The job-log line when the headroom rule cleans slot `n`.
pub fn headroom_detail(n: u32, bytes: u64, growth: &[u64], budget: u64) -> String {
    let most = growth.iter().copied().max().unwrap_or(0);
    let why = if most >= budget / 4 { format!("its recent jobs grew it by up to {}", gib(most)) } else { format!("a job here may grow it by up to {}", gib(expected_growth(growth, budget))) };
    format!("warm slot {n} cleaned before this job: {} → 0, a cold build ({why}, and that would pass {HEADROOM_PERCENT}% of the node's disk budget of {})", gib(bytes), gib(budget))
}

/// Keep `g` as the newest of a slot's last [`GROWTH_KEPT`] growths.
fn push_growth(list: &mut Vec<u64>, g: u64) {
    list.push(g);
    let extra = list.len().saturating_sub(GROWTH_KEPT);
    list.drain(..extra);
}

/// `failed / disk_budget`: the job's warm slot grew past the node's whole
/// disk budget while it ran (a job result for the controller: never
/// retried, no node strike).
pub const DISK_BUDGET: &str = k2_node_proto::share::codes::DISK_BUDGET;

/// The `disk_budget` stop's detail, for the job's row and log.
pub fn disk_budget_detail(bytes: u64, budget: u64) -> String {
    format!(
        "this job's warm target slot reached {}, more than the node's whole disk budget of {}; the node stopped the job and evicts the slot (its next job builds cold). Build less in one job (split it with --shards, or fewer test binaries), or ask the node's owner for a bigger disk budget",
        gib(bytes),
        gib(budget)
    )
}

/// Did a job stopped at `bytes` (past `budget`) inherit what pushed it
/// there? Its slot started at `start_bytes` (left by earlier jobs) and
/// its own growth, `bytes - start_bytes`, stayed under the budget: a cold
/// build would have fit. A slot that started empty (a cold build, or a
/// `--cold-slot` job's cleaned slot) never did.
pub fn inherited_slot(start_bytes: u64, bytes: u64, budget: u64) -> bool {
    start_bytes > 0 && bytes > budget && bytes.saturating_sub(start_bytes) < budget
}

/// The words added to a `disk_budget` detail when the job inherited the
/// slot's size ([`inherited_slot`]) and K2 retries it on a clean slot.
pub fn inherited_detail(start_bytes: u64, bytes: u64, budget: u64) -> String {
    format!(
        "The slot started at {} (left by earlier jobs) and this job grew it by {}, under the budget of {}: {PRODUCT_NAME} retries it once on a clean slot (--cold-slot)",
        gib(start_bytes),
        gib(bytes.saturating_sub(start_bytes)),
        gib(budget)
    )
}

/// Does this `disk_budget` stop end with `Outputs.disk_budget_inherited`
/// (K2 retries the job once on a clean slot)? Only when the job inherited
/// the slot's size ([`BudgetStop::inherited`]), did not already run with
/// `--cold-slot` (`cold_slot`: one retry, never a loop), and its server
/// speaks protocol 12 (`server_protocol`; an older server gets the plain
/// end, with no retry and no words about one).
pub fn cold_retry_due(stop: &BudgetStop, cold_slot: bool, server_protocol: u32) -> bool {
    stop.inherited() && !cold_slot && k2_node_proto::coldslot::offers(server_protocol)
}

/// What a `disk_budget` stop left for the job's end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetStop {
    /// The detail for its row ([`disk_budget_detail`]).
    pub detail: String,
    /// The slot's size when the job started, and at the stop.
    pub start_bytes: u64,
    pub bytes: u64,
    pub budget: u64,
}

impl BudgetStop {
    /// [`inherited_slot`] for this stop.
    pub fn inherited(&self) -> bool {
        inherited_slot(self.start_bytes, self.bytes, self.budget)
    }
}

/// A held slot is walked again after this many times its last walk took…
const MEASURE_GAP_FACTOR: u32 = 20;
/// …at least this long after it…
const MEASURE_GAP_MIN: Duration = Duration::from_secs(60);
/// …and at most this long.
const MEASURE_GAP_MAX: Duration = Duration::from_secs(600);

/// How long after a walk that took `took` a held slot is walked again.
pub fn measure_gap(took: Duration) -> Duration {
    took.saturating_mul(MEASURE_GAP_FACTOR).clamp(MEASURE_GAP_MIN, MEASURE_GAP_MAX)
}

/// One walk of a held slot.
#[derive(Debug, Clone, Copy)]
pub struct Measured {
    pub at: Instant,
    pub took: Duration,
    pub bytes: u64,
    /// The node's free disk when it was walked.
    pub free: u64,
    /// The walk stopped at its entry cap (`bytes` is a floor).
    pub capped: bool,
}

/// Is a held slot due a walk? Never walked yet, its gap is up, or free
/// disk dropped since by more than its room left under `budget` (then at
/// most every 5 walks' time, so a disk filled by other jobs can't make
/// it walk without pause).
pub fn measure_due(last: Option<&Measured>, now: Instant, free: u64, budget: u64) -> bool {
    let Some(m) = last else { return true };
    let since = now.saturating_duration_since(m.at);
    if since >= measure_gap(m.took) {
        return true;
    }
    let dropped = m.free.saturating_sub(free);
    dropped > budget.saturating_sub(m.bytes) && since >= m.took.saturating_mul(5)
}

/// A warm slot a running job holds, as [`Node::busy_slot_pass`] sees it.
#[derive(Debug, Clone)]
pub struct Held {
    pub slot: Slot,
    pub job: String,
    pub generation: u32,
    pub measured: Option<Measured>,
    /// The slot's size when the job started (what it inherited).
    pub start_bytes: u64,
    /// The most a walk measured while the job ran.
    pub peak_bytes: u64,
    /// Walked over the warm cap, or too big to measure (said once in the
    /// node's log; the slot is evicted when the job ends).
    pub over_cap: bool,
    /// Stopped for [`DISK_BUDGET`]: the detail and sizes for its end.
    pub stopped: Option<BudgetStop>,
    /// Walked at [`NEAR_BUDGET_PERCENT`] of the budget or more: said once.
    pub near_said: bool,
    /// That warning, until the job's runner takes it into its log.
    pub near: Option<String>,
}

impl Held {
    fn new(slot: Slot, job: &str, generation: u32, start_bytes: u64) -> Held {
        Held { slot, job: job.to_string(), generation, measured: None, start_bytes, peak_bytes: 0, over_cap: false, stopped: None, near_said: false, near: None }
    }
}

/// A held slot this far into the node's whole disk budget gets one warning
/// line in its job's log (the Kessel Steward's ask, 12-03).
pub const NEAR_BUDGET_PERCENT: u64 = 85;
/// How often a running job's runner asks for that warning (a map lookup).
pub const DISK_NOTE_TICK: Duration = Duration::from_secs(2);

/// Is `bytes` at least [`NEAR_BUDGET_PERCENT`] of `budget`, and not past it?
pub fn near_budget(bytes: u64, budget: u64) -> bool {
    budget > 0 && bytes <= budget && (bytes as u128) * 100 >= (budget as u128) * (NEAR_BUDGET_PERCENT as u128)
}

/// The warning line (without `[k2-node] `).
pub fn near_budget_detail(bytes: u64, budget: u64) -> String {
    let pct = ((bytes as u128) * 100 / (budget.max(1) as u128)) as u64;
    format!(
        "disk warning: this job's warm target slot is {}, {pct}% of the node's whole disk budget of {}; at {} the node stops the job (failed / disk_budget). If it is still growing, build less in one job (split it with --shards, fewer test binaries, debug info off)",
        gib(bytes),
        gib(budget),
        gib(budget)
    )
}

/// What the node keeps beside a warm slot (`.target-<n>.k2meta`,
/// node-only): who used it last and its size, so an operator can tell
/// whose slot it is. The server is also the root it's under.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotMeta {
    /// The server's slot on this node (0 = the owner).
    pub server_slot: Slot,
    pub workspace: String,
    pub job: String,
    pub generation: u32,
    /// Node clock of the last job's start, then its end.
    pub used_at: i64,
    /// Last measured size (0 until one is).
    pub bytes: u64,
}

fn slot_meta_path(project: &Path, n: u32) -> PathBuf {
    project.join(format!(".target-{n}.k2meta"))
}

pub fn read_slot_meta(project: &Path, n: u32) -> Option<SlotMeta> {
    std::fs::read(slot_meta_path(project, n)).ok().and_then(|b| serde_json::from_slice(&b).ok())
}

pub(crate) fn write_slot_meta(project: &Path, n: u32, m: &SlotMeta) {
    let written = serde_json::to_vec(m).map_err(|e| e.to_string()).and_then(|body| crate::util::atomic_write(&slot_meta_path(project, n), &body, 0o600));
    if let Err(e) = written {
        crate::nlog!("slot meta {}: {e}", slot_meta_path(project, n).display());
    }
}

pub(crate) fn remove_slot_meta(project: &Path, n: u32) {
    let _ = std::fs::remove_file(slot_meta_path(project, n));
}

/// `.target-<n>.growth`: how much each of slot `n`'s last
/// [`GROWTH_KEPT`] jobs grew it, oldest first (node-only). No eviction
/// removes it; only the whole project folder going does.
fn slot_growth_path(project: &Path, n: u32) -> PathBuf {
    project.join(format!(".target-{n}.growth"))
}

/// Slot `n`'s recorded growths (none when there is no file).
pub fn read_slot_growth(project: &Path, n: u32) -> Vec<u64> {
    std::fs::read(slot_growth_path(project, n)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Add `g` as the newest of slot `n`'s growths.
fn record_growth(project: &Path, n: u32, g: u64) {
    let mut list = read_slot_growth(project, n);
    push_growth(&mut list, g);
    let p = slot_growth_path(project, n);
    let written = serde_json::to_vec(&list).map_err(|e| e.to_string()).and_then(|body| crate::util::atomic_write(&p, &body, 0o600));
    if let Err(e) = written {
        crate::nlog!("slot growth {}: {e}", p.display());
    }
}

/// `(project cache, n)` of a slot dir `…/<key>/target-<n>`.
fn slot_of_dir(dir: &Path) -> Option<(PathBuf, u32)> {
    let n = dir.file_name()?.to_str()?.strip_prefix("target-")?.parse().ok()?;
    Some((dir.parent()?.to_path_buf(), n))
}

/// What the share pass removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Evicted {
    pub warm: u32,
    pub caches: u32,
    pub job_dirs: u32,
    /// Projects' sccache, cargo home and bun cache (0.47.6).
    pub project_caches: u32,
    pub bytes: u64,
}

impl Evicted {
    fn add(&mut self, o: &Evicted) {
        self.warm += o.warm;
        self.caches += o.caches;
        self.job_dirs += o.job_dirs;
        self.project_caches += o.project_caches;
        self.bytes = self.bytes.saturating_add(o.bytes);
    }

    /// `2 warm slots and 1 job cache, 14 GB`; `None` when nothing went.
    fn what(&self) -> Option<String> {
        let count = |n: u32, one: &str| (n > 0).then(|| format!("{n} {one}{}", if n == 1 { "" } else { "s" }));
        let parts: Vec<String> = [count(self.warm, "warm slot"), count(self.caches, "job cache"), count(self.project_caches, "project build cache"), count(self.job_dirs, "ended job folder")]
            .into_iter()
            .flatten()
            .collect();
        if parts.is_empty() {
            return None;
        }
        Some(format!("{}, {}", parts.join(" and "), gib(self.bytes)))
    }

    /// The one line for the job's log and `k2 compute get`.
    pub fn line(&self) -> Option<String> {
        self.what().map(|w| format!("evicted {w}, to fit this server's disk share on the node"))
    }
}

/// `40 GiB`, `0.3 GiB`: the unit of the disk budget and of shares.
pub(crate) fn gib(b: u64) -> String {
    let g = b as f64 / GIB_F;
    if g >= 10.0 {
        format!("{g:.0} GiB")
    } else {
        format!("{g:.1} GiB")
    }
}
const GIB_F: f64 = (1u64 << 30) as f64;

/// The `tenant_disk_full` stop's detail, for the job's row and log: the
/// share, what was in use, this job's part, what was evicted, and, when
/// the job alone is bigger than the share, that no cleanup could fit it.
pub fn tenant_disk_full_detail(share: u64, used: u64, job: u64, evicted: &Evicted) -> String {
    let head = format!("this server's disk share on the node is {}; it held {} when the node stopped this job, {} of it this job's own files and build output", gib(share), gib(used), gib(job));
    let gone = match evicted.what() {
        Some(w) => format!("the node evicted {w} first"),
        None => "nothing was evicted (nothing idle could have brought it under the share)".to_string(),
    };
    let why = if job > share {
        "the job itself is over the share, so clearing caches can't make it fit: build less in one job (split it with --shards, or fewer test binaries), or ask the node's owner for a bigger share (k2 compute node servers <node> limits <server> disk_gb=<GB>)"
    } else {
        "the rest is other running jobs and data in use: wait for them, or ask the node's owner for a bigger share (k2 compute node servers <node> limits <server> disk_gb=<GB>)"
    };
    format!("{head}; {gone}; {why}")
}

/// A tenant's disk, as the 60 s pass last saw it.
#[derive(Debug, Clone, Default)]
pub struct TenantDisk {
    pub used: u64,
    /// `(node clock, what went)`, newest last, at most [`EVICTIONS_KEPT`].
    evictions: Vec<(i64, Evicted)>,
}
const EVICTIONS_KEPT: usize = 64;

/// A thing the share pass may remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cold {
    pub bytes: u64,
    pub used_at: i64,
}

/// Which of `cold` to remove (indices, coldest first) to bring `used`
/// under `share`: as few as that takes, and none at all when even all of
/// them wouldn't (the job or data in use is over the share by itself).
pub fn coldest_to_evict(cold: &[Cold], used: u64, share: u64) -> Vec<usize> {
    if used <= share {
        return vec![];
    }
    let all: u64 = cold.iter().map(|c| c.bytes).sum();
    if used.saturating_sub(all) > share {
        return vec![];
    }
    let mut order: Vec<usize> = (0..cold.len()).collect();
    order.sort_by_key(|i| cold[*i].used_at);
    let mut left = used;
    let mut out = Vec::new();
    for i in order {
        if left <= share {
            break;
        }
        left = left.saturating_sub(cold[i].bytes);
        out.push(i);
    }
    out
}

/// What the share pass removes.
enum Victim {
    Slot(Idle),
    Cache(super::job_cache::Found),
    /// A project's sccache, cargo home and bun cache (0.47.6).
    Project(super::project_cache::IdleProject),
}

/// One idle warm slot: its server's slot, project cache, project key,
/// number and dir.
struct Idle {
    slot: k2_node_proto::share::Slot,
    project: PathBuf,
    key: String,
    n: u32,
    dir: PathBuf,
}

/// A real directory, not a link to one (review A-disk 1: listings never
/// follow a link a job planted).
fn real_dir(e: &std::fs::DirEntry) -> bool {
    e.file_type().is_ok_and(|f| f.is_dir())
}

/// Delete a secret attempt's job folder, all but its node-only journal
/// (`log`, 0600) (review B-H1). Under the Linux wall each subfolder is first
/// given back to the node by the executor (`Reclaim`, never through a
/// link), as the end-of-job strip does. Blocking. `Err` unless only `log`
/// is left (or the folder is gone): the caller keeps the slot held and
/// tries again; it never frees a slot over a failed delete.
pub(crate) fn delete_secret_tree(admin_socket: &Path, walled: bool, slot: k2_node_proto::share::Slot, root: &Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(root) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("{}: {e}", root.display())),
    };
    if !meta.is_dir() {
        return Err(format!("{} isn't a plain folder", root.display()));
    }
    // The whole tree, its root too, back to the node user first: a job
    // with its own uid (C2) owns its root and every file in it, and its
    // uid is reused only once it owns nothing (`admin::jobpool`).
    if walled {
        let op = crate::admin::jobs::JobOp::Reclaim { path: root.to_path_buf(), slot };
        crate::admin::server::job_request(admin_socket, &op, &[], Duration::from_secs(600)).map_err(|x| format!("reclaim {}: {}: {}", root.display(), x.code, x.message))?;
    }
    let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(root).map_err(|e| format!("{}: {e}", root.display()))?.flatten().filter(|e| e.file_name() != "log").collect();
    for e in &entries {
        let p = e.path();
        if real_dir(e) {
            std::fs::remove_dir_all(&p).map_err(|x| format!("delete {}: {x}", p.display()))?;
        } else {
            std::fs::remove_file(&p).map_err(|x| format!("delete {}: {x}", p.display()))?;
        }
    }
    let left: Vec<String> = std::fs::read_dir(root)
        .map_err(|e| format!("{}: {e}", root.display()))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "log")
        .collect();
    if !left.is_empty() {
        return Err(format!("still in {}: {}", root.display(), left.join(", ")));
    }
    Ok(())
}

/// The job units that are live on this machine right now (loaded and
/// active, activating or deactivating), from `systemctl list-units` as the
/// node user (review round 2, item 4: holds also come from what runs, not
/// only from the ledger). `None` when systemctl can't say.
pub(crate) fn live_job_units() -> Option<Vec<String>> {
    let text = crate::admin::jobs::systemctl(&["list-units", "--all", "--plain", "--no-legend", "--no-pager", "k2job-*"]).ok()?;
    Some(parse_live_units(&text))
}

pub(crate) fn parse_live_units(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut cols = line.split_whitespace().filter(|c| *c != "●" && *c != "*");
        let (Some(unit), Some(_load), Some(active)) = (cols.next(), cols.next(), cols.next()) else { continue };
        if !crate::admin::jobs::valid_unit(unit) || unit.starts_with("k2job-selftest-") {
            continue;
        }
        if matches!(active, "active" | "activating" | "deactivating" | "reloading") {
            out.push(unit.to_string());
        }
    }
    out
}

/// Bytes on disk under a slot (allocated blocks, no link followed), and
/// whether the walk stopped at its caps (`max` entries): then the bytes
/// are a floor.
fn bytes_of(p: &Path, max: u64) -> (u64, bool) {
    super::run::disk_usage_walk_max(p, max)
}

/// A dir's change time in node-clock seconds (0 when unknown): the last
/// use of a slot made before this run.
fn mtime_secs(p: &Path) -> i64 {
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|t| t.as_secs() as i64).unwrap_or(0)
}

impl Node {
    /// Free bytes on the node's disk (`disk_free` fakes it in tests).
    pub fn disk_free_bytes(&self) -> u64 {
        match &self.opts.disk_free {
            Some(f) => f(),
            None => crate::sysinfo::disk(&self.layout().home).0,
        }
    }

    /// Remove everything in an ended job's dir but `keep` (the job's code
    /// worktree through git). Linux wall: the job's trees come back to
    /// the node first (only real dirs: a link is removed as a link, never
    /// handed to root). Returns the entries removed.
    /// `folder_key`: the job's warm folder name (`warm::folder_key`), whose
    /// mirror holds its code worktree.
    pub(crate) async fn strip_job_dir(&self, t: &Tenant, root: &Path, folder_key: Option<&str>, keep: &[&str]) -> usize {
        if !std::fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
            return 0;
        }
        let Ok(rd) = std::fs::read_dir(root) else { return 0 };
        let entries: Vec<(PathBuf, bool)> = rd.flatten().filter(|e| !keep.iter().any(|k| e.file_name() == *k)).map(|e| (e.path(), real_dir(&e))).collect();
        if entries.is_empty() {
            return 0;
        }
        let doomed: Vec<PathBuf> = entries.iter().map(|(p, _)| p.clone()).collect();
        if matches!(self.wall, Wall::JobUser { .. }) {
            for (p, _) in entries.iter().filter(|(_, dir)| *dir) {
                let op = crate::admin::jobs::JobOp::Reclaim { path: p.clone(), slot: t.slot };
                if let Err(e) = self.job_op(op, vec![], Duration::from_secs(600)).await {
                    crate::nlog!("reclaim {}: {e}", p.display());
                }
            }
        }
        let src = root.join("src");
        // A row's key from before arrival checks may not be a plain name
        // (review B F5): then no git on another folder, only the delete.
        let project_key = folder_key.filter(|k| k2_node_proto::frames::valid_project_key(k));
        if let (Some(pk), true) = (project_key, entries.iter().any(|(p, dir)| *dir && *p == src)) {
            if let Some(g) = Git::find(&self.layout().git_home(), &crate::util::base_path(&self.layout().home)) {
                g.worktree_remove(&t.paths.mirror(pk), &src).await;
            }
        }
        let mut n = 0;
        let list = doomed.clone();
        let removed = tokio::task::spawn_blocking(move || {
            let mut n = 0;
            for p in list {
                let r = match std::fs::symlink_metadata(&p) {
                    Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p),
                    Ok(_) => std::fs::remove_file(&p),
                    Err(_) => continue,
                };
                match r {
                    Ok(()) => n += 1,
                    Err(e) => crate::nlog!("remove {}: {e}", p.display()),
                }
            }
            n
        })
        .await;
        if let Ok(r) = removed {
            n = r;
        }
        n
    }

    /// A warm slot's job ended: measure it, then keep the warm slots
    /// under [`warm_cap`] (this one first when it alone is over). `held`
    /// is what [`Self::busy_slot_pass`] saw while the job ran: a slot it
    /// already walked over the cap isn't walked again (it goes anyway).
    /// The slot's growth file records how much the job grew it.
    pub(crate) async fn after_slot_use(self: &Arc<Self>, dir: &Path, held: Option<Held>) {
        let known_over = held.as_ref().filter(|h| h.over_cap).and_then(|h| h.measured).map(|m| (m.bytes, m.capped));
        let (bytes, capped) = match known_over {
            Some(b) => b,
            None => {
                let (d, max) = (dir.to_path_buf(), self.opts.slot_walk_max);
                tokio::task::spawn_blocking(move || bytes_of(&d, max)).await.unwrap_or((0, false))
            }
        };
        let now = self.now();
        self.slot_use.lock().unwrap().insert(dir.to_path_buf(), SlotUse { bytes, used_at: now, capped });
        if let Some((project, n)) = slot_of_dir(dir) {
            if let Some(mut m) = read_slot_meta(&project, n) {
                (m.bytes, m.used_at) = (bytes, now);
                write_slot_meta(&project, n, &m);
            }
            // Before the trim, which may evict the slot: a job that grew
            // it past the cap is the one the headroom rule must remember.
            if let Some(h) = &held {
                record_growth(&project, n, bytes.max(h.peak_bytes).saturating_sub(h.start_bytes));
            }
        }
        self.trim_warm_slots().await;
    }

    /// Rule 1 (module doc): before a job builds in the warm slot it
    /// leased. A slot over [`warm_cap`] is evicted (the job gets it
    /// empty, `cold`); idle slots go until all fit; if they still don't,
    /// the leased one goes too. A slot too big to measure goes too, and
    /// one without headroom for this job's expected growth. Then the
    /// slot's meta names this job. Returns the lines for the job's log.
    pub(crate) async fn fit_leased_slot(self: &Arc<Self>, t: &Tenant, l: &mut Lease, job: &str, generation: u32, workspace: &str) -> Vec<String> {
        let Some(n) = l.slot else { return vec![] };
        let Some((project, _)) = slot_of_dir(&l.dir) else { return vec![] };
        let (budget, cap) = {
            let local = self.local.lock().unwrap();
            (local.policy.disk_budget_bytes, warm_cap(&local.policy))
        };
        let size = self.slot_size(&l.dir).await;
        let bytes = size.bytes;
        let growth = read_slot_growth(&project, n);
        let mut lines = Vec::new();
        let mut gone = false;
        if size.capped {
            gone = self.evict_leased_slot(t.slot, &project, n, &l.dir).await;
            if gone {
                crate::nlog!("warm slot {} evicted before job {job} (slot {}): too big to measure ({} counted before the walk's cap)", l.dir.display(), t.slot, gib(bytes));
                lines.push(format!("warm slot {n} was too big to measure (over 2 million files): cleaned before this job, a cold build"));
            }
        } else if bytes > cap {
            gone = self.evict_leased_slot(t.slot, &project, n, &l.dir).await;
            if gone {
                crate::nlog!("warm slot {} evicted before job {job} (slot {}): {}, over the warm cap of {}", l.dir.display(), t.slot, gib(bytes), gib(cap));
                lines.push(format!("warm slot {n} held {}, over the node's warm cap of {} (half its disk budget): evicted before this job, which builds cold", gib(bytes), gib(cap)));
            }
        } else {
            self.trim_warm_slots().await;
            let total: u64 = self.slot_use.lock().unwrap().iter().filter(|(d, _)| d.exists()).map(|(_, u)| u.bytes).sum();
            if total > cap && bytes > 0 {
                gone = self.evict_leased_slot(t.slot, &project, n, &l.dir).await;
                if gone {
                    crate::nlog!("warm slot {} evicted before job {job} (slot {}): all warm slots hold {}, over the warm cap of {}, and the rest are in use", l.dir.display(), t.slot, gib(total), gib(cap));
                    lines.push(format!("warm slot {n} evicted before this job, which builds cold: the node's warm slots together hold {}, over its warm cap of {}", gib(total), gib(cap)));
                }
            }
        }
        // Headroom: room for what this slot's jobs have grown it by.
        let expected = expected_growth(&growth, budget);
        if !gone && bytes > 0 && past_headroom(bytes, expected, budget) {
            gone = self.evict_leased_slot(t.slot, &project, n, &l.dir).await;
            if gone {
                crate::nlog!("warm slot {} evicted before job {job} (slot {}): {} plus {} expected growth would pass {HEADROOM_PERCENT}% of the disk budget of {}", l.dir.display(), t.slot, gib(bytes), gib(expected), gib(budget));
                lines.push(headroom_detail(n, bytes, &growth, budget));
            }
        }
        if gone {
            l.warmth = "cold";
        }
        let kept = if gone { 0 } else { bytes };
        write_slot_meta(&project, n, &SlotMeta { server_slot: t.slot, workspace: workspace.to_string(), job: job.to_string(), generation, used_at: self.now(), bytes: kept });
        self.slot_holds.lock().unwrap().insert(l.dir.clone(), Held::new(t.slot, job, generation, kept));
        lines
    }

    /// Take the slot a starting job leased out of the way: renamed under
    /// the slot lock (the job gets an empty dir in its place), deleted in
    /// the background (a big slot takes a while; a delete cut short goes
    /// with the next guard pass). False when there was nothing to move.
    async fn evict_leased_slot(self: &Arc<Self>, server: Slot, project: &Path, n: u32, dir: &Path) -> bool {
        let to = {
            let slots = self.slots.lock().unwrap();
            if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
                return false;
            }
            let to = project.join(format!("{EVICTED_PREFIX}target-{n}-{}", k2_node_proto::crypto::random_id().unwrap_or_else(|_| self.now().to_string())));
            if let Err(e) = std::fs::rename(dir, &to) {
                crate::nlog!("evict {}: {e}", dir.display());
                return false;
            }
            slots.forget(project, n);
            to
        };
        self.slot_use.lock().unwrap().remove(dir);
        remove_slot_meta(project, n);
        let me = self.clone();
        tokio::spawn(async move { me.delete_evicted(server, to).await });
        true
    }

    /// `--cold-slot` (protocol 12, `Src.cold_slot`): the job asked for an
    /// empty target, so the warm slot it leased is taken out of the way
    /// before it starts, as rule 1 does ([`Self::evict_leased_slot`]): the
    /// job builds cold, and the slot is warm again for later jobs. Call it
    /// before [`Self::fit_leased_slot`], which then names this job in the
    /// slot's meta. A job-private lease or an empty slot is a clean target
    /// as it is. Returns the line for the job's log.
    pub(crate) async fn clean_leased_slot(self: &Arc<Self>, t: &Tenant, l: &mut Lease, job: &str) -> String {
        const CLEAN: &str = "a clean target (--cold-slot)";
        let Some(n) = l.slot else { return CLEAN.into() };
        let Some((project, _)) = slot_of_dir(&l.dir) else { return CLEAN.into() };
        let bytes = self.slot_size(&l.dir).await.bytes;
        l.warmth = "cold";
        if !self.evict_leased_slot(t.slot, &project, n, &l.dir).await || bytes == 0 {
            return CLEAN.into();
        }
        crate::nlog!("warm slot {} cleaned before job {job} (slot {}, --cold-slot): {}", l.dir.display(), t.slot, gib(bytes));
        format!("warm slot {n} cleaned before this job (--cold-slot): {} → 0, a cold build", gib(bytes))
    }

    /// A held slot is given back (its job ended, before the job-end
    /// trim): what the busy-slot pass saw of it.
    pub(crate) fn unhold_slot(&self, dir: &Path) -> Option<Held> {
        self.slot_holds.lock().unwrap().remove(dir)
    }

    /// An adopted job holds its slot again (update continuity).
    /// Its size at its start is still in the slot's meta.
    pub(crate) fn rehold_slot(&self, dir: PathBuf, server: Slot, job: &str, generation: u32) {
        let start = slot_of_dir(&dir).and_then(|(project, n)| read_slot_meta(&project, n)).map(|m| m.bytes).unwrap_or(0);
        self.slot_holds.lock().unwrap().insert(dir, Held::new(server, job, generation, start));
    }

    /// The disk warning for this job's log, once ([`NEAR_BUDGET_PERCENT`]):
    /// its runner asks every few seconds and writes it into its own
    /// journal (the one writer of that journal).
    pub(crate) fn take_disk_warning(&self, server: Slot, job: &str, generation: u32) -> Option<String> {
        self.slot_holds.lock().unwrap().values_mut().find(|h| h.slot == server && h.job == job && h.generation == generation).and_then(|h| h.near.take())
    }

    /// The `disk_budget` stop of a job the busy-slot pass stopped.
    pub(crate) fn disk_budget_stop(&self, server: Slot, job: &str, generation: u32) -> Option<BudgetStop> {
        self.slot_holds.lock().unwrap().values().find(|h| h.slot == server && h.job == job && h.generation == generation).and_then(|h| h.stopped.clone())
    }

    /// Rule 2 (module doc): walk the slots running jobs hold, when due.
    /// Past the whole disk budget the job stops (`failed / disk_budget`);
    /// over the warm cap it runs on and its slot goes when it ends.
    /// Nothing is deleted here, and nothing of a slot under the budget is
    /// touched. Returns the jobs it stopped, `(slot, job_id)`.
    pub async fn busy_slot_pass(self: &Arc<Self>) -> Vec<(Slot, String)> {
        let (budget, cap) = {
            let l = self.local.lock().unwrap();
            (l.policy.disk_budget_bytes, warm_cap(&l.policy))
        };
        if budget == 0 {
            return vec![];
        }
        let free = self.disk_free_bytes();
        let now = Instant::now();
        let due: Vec<PathBuf> = self.slot_holds.lock().unwrap().iter().filter(|(_, h)| h.stopped.is_none() && measure_due(h.measured.as_ref(), now, free, budget)).map(|(d, _)| d.clone()).collect();
        let mut out = Vec::new();
        for dir in due {
            let (d, max) = (dir.clone(), self.opts.slot_walk_max);
            let Ok(((bytes, capped), took)) = tokio::task::spawn_blocking(move || {
                let t0 = Instant::now();
                (bytes_of(&d, max), t0.elapsed())
            })
            .await
            else {
                continue;
            };
            let (server, job, generation, newly_over) = {
                let mut holds = self.slot_holds.lock().unwrap();
                // The job ended while its slot was walked.
                let Some(h) = holds.get_mut(&dir) else { continue };
                h.measured = Some(Measured { at: Instant::now(), took, bytes, free, capped });
                h.peak_bytes = h.peak_bytes.max(bytes);
                // Too big to measure counts as over the cap.
                let over = bytes > cap || capped;
                let newly = over && !h.over_cap;
                h.over_cap |= over;
                if near_budget(bytes, budget) && !h.near_said {
                    h.near_said = true;
                    h.near = Some(near_budget_detail(bytes, budget));
                    crate::nlog!("warm slot {}: {}, {}% of the node's whole disk budget of {}: job {} (slot {}) warned", dir.display(), gib(bytes), NEAR_BUDGET_PERCENT, gib(budget), h.job, h.slot);
                }
                (h.slot, h.job.clone(), h.generation, newly)
            };
            if bytes > budget {
                let stopped = {
                    let jobs = self.jobs.lock().unwrap();
                    match jobs.get(&(server, job.clone())) {
                        Some(j) if j.generation == generation && j.stop.borrow().is_none() => {
                            j.stop.send_replace(Some(StopReason { state: JobState::Failed, reason: DISK_BUDGET.into() }));
                            true
                        }
                        _ => false,
                    }
                };
                if stopped {
                    if let Some(h) = self.slot_holds.lock().unwrap().get_mut(&dir) {
                        h.stopped = Some(BudgetStop { detail: disk_budget_detail(bytes, budget), start_bytes: h.start_bytes, bytes, budget });
                    }
                    crate::nlog!("warm slot {}: {}, over the node's whole disk budget of {}: stopping job {job} (slot {server}); the slot is evicted when it ends", dir.display(), gib(bytes), gib(budget));
                    out.push((server, job));
                }
            } else if newly_over {
                let more = if capped { " or more (too big to measure)" } else { "" };
                crate::nlog!("warm slot {}: {}{more}, over the warm cap of {} (budget {}): job {job} (slot {server}) runs on; the slot is evicted when it ends", dir.display(), gib(bytes), gib(cap), gib(budget));
            }
        }
        out
    }

    /// Evict idle warm slots until all slots together fit [`warm_cap`]:
    /// any one over the cap alone, then the least recently used.
    /// Returns the evicted dirs and their bytes.
    pub(crate) async fn trim_warm_slots(self: &Arc<Self>) -> Vec<(PathBuf, u64)> {
        let cap = warm_cap(&self.local.lock().unwrap().policy);
        let idle = self.idle_slots();
        self.measure_idle_slots(&idle).await;
        let uses = self.slot_use.lock().unwrap().clone();
        let mut total: u64 = uses.iter().filter(|(d, _)| d.exists()).map(|(_, u)| u.bytes).sum();
        let mut order: Vec<&Idle> = idle.iter().collect();
        // Over the cap alone (or too big to measure) first, then oldest
        // use first.
        let over = |u: &SlotUse| u.bytes > cap || u.capped;
        order.sort_by_key(|s| {
            let u = uses.get(&s.dir).copied().unwrap_or_default();
            (!over(&u), u.used_at)
        });
        let mut out = Vec::new();
        for s in order {
            let u = uses.get(&s.dir).copied().unwrap_or_default();
            if total <= cap && !over(&u) {
                continue;
            }
            if self.evict_slot(s).await {
                crate::nlog!("warm slot {} evicted: {} (warm cap {})", s.dir.display(), gib(u.bytes), gib(cap));
                total = total.saturating_sub(u.bytes);
                out.push((s.dir.clone(), u.bytes));
            }
        }
        out
    }

    /// Measure idle slots we have no size for (made before this run).
    async fn measure_idle_slots(&self, idle: &[Idle]) {
        for s in idle {
            self.slot_size(&s.dir).await;
        }
    }

    /// A slot's size and last use: as this run last measured it; else as
    /// its meta says (measured when its last job ended: no walk after a
    /// restart); else walked now. 0 for no slot.
    async fn slot_size(&self, dir: &Path) -> SlotUse {
        if let Some(u) = self.slot_use.lock().unwrap().get(dir).copied() {
            return u;
        }
        if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
            return SlotUse::default();
        }
        let meta = slot_of_dir(dir).and_then(|(project, n)| read_slot_meta(&project, n)).filter(|m| m.bytes > 0);
        let u = match meta {
            Some(m) => SlotUse { bytes: m.bytes, used_at: m.used_at, capped: false },
            None => {
                let (d, max) = (dir.to_path_buf(), self.opts.slot_walk_max);
                let (bytes, capped) = tokio::task::spawn_blocking(move || bytes_of(&d, max)).await.unwrap_or((0, false));
                SlotUse { bytes, used_at: mtime_secs(dir), capped }
            }
        };
        self.slot_use.lock().unwrap().insert(dir.to_path_buf(), u);
        u
    }

    /// Every warm slot no job holds right now, in every tenant's cache.
    fn idle_slots(&self) -> Vec<Idle> {
        let slots = self.slots.lock().unwrap();
        let mut out = Vec::new();
        for t in self.tenants() {
            let Ok(rd) = std::fs::read_dir(t.paths.cache()) else { continue };
            for project in rd.flatten() {
                if !real_dir(&project) {
                    continue;
                }
                let key = project.file_name().to_string_lossy().into_owned();
                let Ok(inner) = std::fs::read_dir(project.path()) else { continue };
                for e in inner.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let Some(n) = name.strip_prefix("target-").and_then(|n| n.parse::<u32>().ok()) else { continue };
                    if slots.is_busy(&key, n) || !real_dir(&e) {
                        continue;
                    }
                    out.push(Idle { slot: t.slot, project: project.path(), key: key.clone(), n, dir: e.path() });
                }
            }
        }
        out
    }

    /// Take one idle slot out of the pool (renamed under the slot lock, so
    /// no lease races it) and delete it. False when a job holds it now.
    async fn evict_slot(&self, s: &Idle) -> bool {
        let gone = {
            let slots = self.slots.lock().unwrap();
            if slots.is_busy(&s.key, s.n) {
                return false;
            }
            let to = s.project.join(format!("{EVICTED_PREFIX}target-{}-{}", s.n, k2_node_proto::crypto::random_id().unwrap_or_else(|_| self.now().to_string())));
            if let Err(e) = std::fs::rename(&s.dir, &to) {
                crate::nlog!("evict {}: {e}", s.dir.display());
                return false;
            }
            slots.forget(&s.project, s.n);
            to
        };
        self.slot_use.lock().unwrap().remove(&s.dir);
        remove_slot_meta(&s.project, s.n);
        self.delete_evicted(s.slot, gone).await;
        true
    }

    async fn delete_evicted(&self, slot: k2_node_proto::share::Slot, p: PathBuf) {
        if matches!(self.wall, Wall::JobUser { .. }) && std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) {
            let op = crate::admin::jobs::JobOp::Reclaim { path: p.clone(), slot };
            if let Err(e) = self.job_op(op, vec![], Duration::from_secs(600)).await {
                crate::nlog!("reclaim {}: {e}", p.display());
            }
        }
        let shown = p.display().to_string();
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&p)).await {
            crate::nlog!("remove {shown}: {e}");
        }
    }

    /// Leftover `.evicted-…` dirs (a delete cut short) in every cache.
    async fn sweep_evicted(&self) {
        let mut found = Vec::new();
        for t in self.tenants() {
            let Ok(rd) = std::fs::read_dir(t.paths.cache()) else { continue };
            for project in rd.flatten().filter(real_dir) {
                let Ok(inner) = std::fs::read_dir(project.path()) else { continue };
                for e in inner.flatten() {
                    if e.file_name().to_string_lossy().starts_with(EVICTED_PREFIX) {
                        found.push((t.slot, e.path()));
                    }
                }
            }
        }
        for (slot, p) in found {
            self.delete_evicted(slot, p).await;
        }
    }

    /// Ended jobs' dirs, but for their journal (not yet cleaned by the
    /// janitor, not running). Returns the dirs touched.
    async fn strip_ended_job_dirs(&self) -> usize {
        let mut n = 0;
        for t in self.tenants() {
            n += self.strip_ended_job_dirs_of(&t).await;
        }
        n
    }

    /// [`Self::strip_ended_job_dirs`] for one tenant.
    async fn strip_ended_job_dirs_of(&self, t: &Tenant) -> usize {
        let mine = self.running_by_tenant().get(&t.slot).cloned().unwrap_or_default();
        let rows = t.ledger.lock().unwrap().all().unwrap_or_default();
        let mut n = 0;
        for r in rows {
            if !r.state.is_terminal() || r.cleaned || mine.contains(&r.job_id) || !k2_node_proto::frames::valid_job_id(&r.job_id) {
                continue;
            }
            let dir = t.paths.job_dir(&r.job_id, r.generation);
            if self.strip_job_dir(t, &dir, r.plan.src.as_ref().map(|s| t.folder_key(&r.plan.workspace_id, &s.project_key)).as_deref(), PRESSURE_KEEP).await > 0 {
                n += 1;
            }
        }
        n
    }

    /// One tenant's disk against its share: measure it, and when it's over,
    /// evict what's its own and idle (the module doc). Returns whether it
    /// is still over. `budget` turns a share's GB into bytes (tests scale
    /// it down).
    pub(crate) async fn tenant_share_pass(self: &Arc<Self>, t: &Arc<Tenant>, budget: impl Fn(u32) -> u64) -> bool {
        if t.is_owner() {
            return false;
        }
        let Ok(entry) = crate::admin::jobs::tenant_entry(&self.layout().config, t.slot) else { return false };
        let share = budget(entry.disk_gb);
        let (mut used, mut capped) = self.tenant_walk(t).await;
        let mut gone = Evicted::default();
        if !capped && used > share {
            let before = used;
            let n = self.strip_ended_job_dirs_of(t).await as u32;
            if n > 0 {
                (used, capped) = self.tenant_walk(t).await;
                gone.job_dirs = n;
                gone.bytes = before.saturating_sub(used);
            }
        }
        if !capped && used > share {
            let (victims, cold) = self.idle_of(t).await;
            let picks = coldest_to_evict(&cold, used, share);
            for i in &picks {
                let done = match &victims[*i] {
                    Victim::Slot(s) => self.evict_slot(s).await,
                    Victim::Cache(f) => {
                        let (n, f) = (self.clone(), f.clone());
                        tokio::task::spawn_blocking(move || n.evict_job_cache(&f)).await.unwrap_or(false)
                    }
                    Victim::Project(p) => {
                        let (n, p) = (self.clone(), p.clone());
                        tokio::task::spawn_blocking(move || n.evict_project_cache(&p)).await.unwrap_or(false)
                    }
                };
                if done {
                    match victims[*i] {
                        Victim::Slot(_) => gone.warm += 1,
                        Victim::Cache(_) => gone.caches += 1,
                        Victim::Project(_) => gone.project_caches += 1,
                    }
                    gone.bytes = gone.bytes.saturating_add(cold[*i].bytes);
                }
            }
            if !picks.is_empty() {
                (used, capped) = self.tenant_walk(t).await;
            }
        }
        if let Some(line) = gone.line() {
            crate::nlog!("slot {}: {line} ({} of {} used now)", t.slot, gib(used), gib(share));
        }
        let now = self.now();
        let mut all = self.tenant_disk.lock().unwrap();
        let d = all.entry(t.slot).or_default();
        d.used = used;
        if gone != Evicted::default() {
            d.evictions.push((now, gone));
            if d.evictions.len() > EVICTIONS_KEPT {
                d.evictions.remove(0);
            }
        }
        capped || used > share
    }

    /// Allocated bytes under `t`'s root, and whether the walk hit its caps.
    async fn tenant_walk(&self, t: &Tenant) -> (u64, bool) {
        let root = t.paths.root();
        tokio::task::spawn_blocking(move || super::run::disk_usage_walk(&root)).await.unwrap_or((0, false))
    }

    /// `t`'s own idle warm slots and job caches, with their sizes and last
    /// use (same index in both lists).
    async fn idle_of(self: &Arc<Self>, t: &Arc<Tenant>) -> (Vec<Victim>, Vec<Cold>) {
        let idle: Vec<Idle> = self.idle_slots().into_iter().filter(|s| s.slot == t.slot).collect();
        self.measure_idle_slots(&idle).await;
        let uses = self.slot_use.lock().unwrap().clone();
        let mut cold = Vec::new();
        let mut victims = Vec::new();
        for s in idle {
            let u = uses.get(&s.dir).copied().unwrap_or_default();
            cold.push(Cold { bytes: u.bytes, used_at: u.used_at });
            victims.push(Victim::Slot(s));
        }
        let (n, ten) = (self.clone(), t.clone());
        for (f, bytes) in tokio::task::spawn_blocking(move || n.idle_job_caches(&ten)).await.unwrap_or_default() {
            cold.push(Cold { bytes, used_at: f.meta.used_at });
            victims.push(Victim::Cache(f));
        }
        let (n, slot) = (self.clone(), t.slot);
        for p in tokio::task::spawn_blocking(move || n.idle_project_caches(Some(slot), true)).await.unwrap_or_default() {
            cold.push(Cold { bytes: p.bytes, used_at: p.used_at });
            victims.push(Victim::Project(p));
        }
        (victims, cold)
    }

    /// What the last pass measured for this tenant.
    pub(crate) fn tenant_disk_used(&self, slot: k2_node_proto::share::Slot) -> Option<u64> {
        self.tenant_disk.lock().unwrap().get(&slot).map(|d| d.used)
    }

    /// Everything evicted for this tenant since `since` (node clock).
    pub(crate) fn evicted_since(&self, slot: k2_node_proto::share::Slot, since: i64) -> Evicted {
        let mut sum = Evicted::default();
        if let Some(d) = self.tenant_disk.lock().unwrap().get(&slot) {
            for (_, e) in d.evictions.iter().filter(|(at, _)| *at >= since) {
                sum.add(e);
            }
        }
        sum
    }

    /// The `tenant_disk_full` detail for a job that just stopped (its files
    /// are still there). `target` is its build output, counted when it
    /// lives outside the job's folder (a warm slot).
    pub(crate) async fn tenant_disk_full_text(&self, t: &Tenant, root: PathBuf, target: PathBuf, evicted: Evicted) -> String {
        let share = crate::admin::jobs::tenant_entry(&self.layout().config, t.slot).map(|e| u64::from(e.disk_gb) << 30).unwrap_or(0);
        let (used, _) = self.tenant_walk(t).await;
        let job = tokio::task::spawn_blocking(move || {
            let outside = if target.starts_with(&root) { 0 } else { super::run::disk_usage(&target) };
            super::run::disk_usage(&root).saturating_add(outside)
        })
        .await
        .unwrap_or(0);
        tenant_disk_full_detail(share, used, job, &evicted)
    }

    /// One guard pass (see the module doc). Returns the jobs it stopped,
    /// `(slot, job_id)`.
    pub async fn disk_guard_pass(self: &Arc<Self>) -> Vec<(k2_node_proto::share::Slot, String)> {
        self.disk_guard_pass_with(|gb| u64::from(gb) << 30).await
    }

    /// The other server with running jobs furthest over its disk share
    /// (`disk_gb`, measured as the V74 scan does), with its overage.
    /// `budget` turns a share's GB into bytes (tests scale it down).
    async fn furthest_over_share(&self, budget: impl Fn(u32) -> u64) -> Option<(k2_node_proto::share::Slot, u64)> {
        let running = self.running_by_tenant();
        let mut worst: Option<(k2_node_proto::share::Slot, u64)> = None;
        for t in self.tenants() {
            // The owner is never ranked, by design: the box is theirs, and
            // their own jobs filling it may cost a tenant its job. Real
            // per-uid or project quotas (and ranking the owner) are 0.46.4
            // (security review B, F1).
            if t.is_owner() || !running.get(&t.slot).is_some_and(|v| !v.is_empty()) {
                continue;
            }
            let Ok(e) = crate::admin::jobs::tenant_entry(&self.layout().config, t.slot) else { continue };
            let share = budget(e.disk_gb);
            let root = t.paths.root();
            let (used, capped) = tokio::task::spawn_blocking(move || super::run::disk_usage_walk(&root)).await.unwrap_or((0, false));
            // A walk that hit its caps (data hidden past 256 levels or 2
            // million entries) counts as furthest over (review B F1).
            if capped {
                crate::nlog!("warning: server slot {}'s folder hit the disk walk's cap ({} counted so far); ranked furthest over its share", t.slot, gib(used));
            }
            let over = if capped { u64::MAX } else { used.saturating_sub(share) };
            if over > 0 && worst.is_none_or(|(_, w)| over > w) {
                worst = Some((t.slot, over));
            }
        }
        worst
    }

    async fn disk_guard_pass_with(self: &Arc<Self>, budget: impl Fn(u32) -> u64) -> Vec<(k2_node_proto::share::Slot, String)> {
        let floor = self.local.lock().unwrap().policy.disk_floor_bytes;
        if floor == 0 {
            return vec![];
        }
        let mut free = self.disk_free_bytes();
        if free >= floor.saturating_add(RECLAIM_MARGIN) {
            return vec![];
        }
        self.sweep_evicted().await;
        free = self.disk_free_bytes();
        if free < floor.saturating_add(RECLAIM_MARGIN) {
            let n = self.strip_ended_job_dirs().await;
            if n > 0 {
                crate::nlog!("disk low ({} free, floor {}): stripped {n} ended job dir(s)", gib(free), gib(floor));
            }
            free = self.disk_free_bytes();
        }
        if free < floor.saturating_add(RECLAIM_MARGIN) {
            let mut idle = self.idle_slots();
            let uses = self.slot_use.lock().unwrap().clone();
            idle.sort_by_key(|s| uses.get(&s.dir).map(|u| u.used_at).unwrap_or(0));
            for s in &idle {
                if self.disk_free_bytes() >= floor.saturating_add(RECLAIM_MARGIN) {
                    break;
                }
                if self.evict_slot(s).await {
                    crate::nlog!("disk low: evicted warm slot {}", s.dir.display());
                }
            }
            free = self.disk_free_bytes();
        }
        // Then idle job caches (`--cache NAME`), least recently used first:
        // rebuilt from scratch by their next run, like a warm slot.
        if free < floor.saturating_add(RECLAIM_MARGIN) {
            let n = self.clone();
            let target = floor.saturating_add(RECLAIM_MARGIN);
            let gone = tokio::task::spawn_blocking(move || {
                n.sweep_evicted_job_caches();
                n.evict_job_caches_for_disk(|| n.disk_free_bytes() >= target)
            })
            .await
            .unwrap_or(0);
            if gone > 0 {
                crate::nlog!("disk low ({} free, floor {}): evicted {gone} idle job cache(s)", gib(free), gib(floor));
            }
            free = self.disk_free_bytes();
        }
        // Then idle projects' build caches (sccache, cargo home, bun
        // cache), least recently used first: their next job fills them.
        if free < floor.saturating_add(RECLAIM_MARGIN) {
            let n = self.clone();
            let target = floor.saturating_add(RECLAIM_MARGIN);
            let gone = tokio::task::spawn_blocking(move || n.evict_project_caches_for_disk(|| n.disk_free_bytes() >= target)).await.unwrap_or(0);
            if gone > 0 {
                crate::nlog!("disk low ({} free, floor {}): evicted {gone} idle project build cache(s)", gib(free), gib(floor));
            }
            free = self.disk_free_bytes();
        }
        if free >= floor {
            return vec![];
        }
        // Still under the floor: one job stops a pass (its dir goes when it
        // ends, then the next pass looks again). See [`disk_victim`].
        let over = self.furthest_over_share(budget).await;
        let jobs = self.jobs.lock().unwrap();
        let cands: Vec<Candidate> = jobs
            .iter()
            // A lingering unit's stand-in (review B-M2) isn't a job to stop.
            .filter(|((_, id), j)| j.stop.borrow().is_none() && !id.starts_with(super::LINGER_PREFIX))
            .map(|((slot, _), j)| Candidate { slot: *slot, seq: j.seq, gate: j.gate })
            .collect();
        let Some(pick) = disk_victim(&cands, over.map(|(s, _)| s)) else { return vec![] };
        let picked = cands[pick];
        let Some(((slot, job), j)) = jobs.iter().find(|((s, id), j)| *s == picked.slot && j.seq == picked.seq && j.stop.borrow().is_none() && !id.starts_with(super::LINGER_PREFIX)) else {
            return vec![];
        };
        let why = over.map(|(s, b)| format!(", server slot {s} is {} MiB over its disk share", b >> 20)).unwrap_or_default();
        crate::nlog!("disk low ({} free, floor {}{why}): stopping job {job} (slot {slot})", gib(free), gib(floor));
        j.stop.send_replace(Some(StopReason { state: JobState::Failed, reason: refusal::DISK_LOW.into() }));
        vec![(*slot, job.clone())]
    }

    pub(super) fn spawn_disk_guard(self: &Arc<Self>) {
        let node = Arc::downgrade(self);
        let every = self.opts.disk_poll;
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let Some(n) = node.upgrade() else { return };
                n.reap_orphans();
                n.busy_slot_pass().await;
                n.disk_guard_pass().await;
                n.gens_sweep().await;
            }
        });
    }
}

/// A running job as the disk guard weighs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub slot: k2_node_proto::share::Slot,
    pub seq: u64,
    pub gate: bool,
}

/// Which running job the disk guard stops (an index into `cands`).
///
/// 1. A CI job (`gate`: a release build, plan-ci-release-on-k2-compute
///    G5) only when no other job is left: before 0.46.4 the newest job
///    paid, and a release build submitted last was exactly that job.
/// 2. Among the rest, the server furthest over its disk share pays first
///    (`over`), so no server fills the disk to get another's job stopped
///    (review A-disk 3)…
/// 3. …its newest job; with none over (or none of its jobs left), the
///    newest job on the node.
///
/// Priority and Normal are one band here (prd-compute-job-tiers-v1 T6):
/// Priority needs no permission, so sparing it would let any agent shield
/// its job by flagging it. The disk guard is a safety stop, not a tier
/// action.
pub fn disk_victim(cands: &[Candidate], over: Option<k2_node_proto::share::Slot>) -> Option<usize> {
    let any_plain = cands.iter().any(|c| !c.gate);
    let pool: Vec<usize> = (0..cands.len()).filter(|i| !any_plain || !cands[*i].gate).collect();
    let mine: Vec<usize> = pool.iter().copied().filter(|i| over.is_some_and(|s| cands[*i].slot == s)).collect();
    let from = if mine.is_empty() { &pool } else { &mine };
    from.iter().copied().max_by_key(|i| cands[*i].seq)
}

/// The `disk_low` stop's detail for the job's row and log.
pub fn disk_low_detail(free: u64, floor: u64) -> String {
    format!("free disk fell under the node's floor ({} free, floor {}); the job was stopped so the disk doesn't fill", gib(free), gib(floor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Layout;
    use std::sync::atomic::{AtomicU64, Ordering};

    const GIB: u64 = 1 << 30;

    /// G5 (plan-ci-release-on-k2-compute-v1): the release build is
    /// likely the newest job, and the guard used to stop the newest. A
    /// gate job is stopped only when nothing else is left.
    #[test]
    fn the_disk_guard_stops_a_gate_job_only_when_nothing_else_runs() {
        let c = |slot: k2_node_proto::share::Slot, seq: u64, gate: bool| Candidate { slot, seq, gate };
        // The gate is newest: the newest plain job pays instead.
        let cands = [c(0, 1, false), c(1, 2, false), c(1, 3, true)];
        assert_eq!(disk_victim(&cands, None), Some(1));
        // The server over its share pays first, its plain job…
        let cands = [c(0, 5, false), c(1, 2, false), c(1, 9, true)];
        assert_eq!(disk_victim(&cands, Some(1)), Some(1));
        // …and when its only job is a gate, another server's plain job
        // goes before any gate (the plan's rule: never a gate while a
        // batch job exists).
        let cands = [c(0, 5, false), c(1, 9, true)];
        assert_eq!(disk_victim(&cands, Some(1)), Some(0));
        // Only gates left: the over server's newest gate, else the newest.
        let cands = [c(0, 5, true), c(1, 4, true)];
        assert_eq!(disk_victim(&cands, Some(1)), Some(1));
        assert_eq!(disk_victim(&cands, None), Some(0));
        // Unchanged without gates: newest, or the over server's newest.
        let cands = [c(0, 7, false), c(2, 3, false), c(2, 4, false)];
        assert_eq!(disk_victim(&cands, None), Some(0));
        assert_eq!(disk_victim(&cands, Some(2)), Some(2));
        assert_eq!(disk_victim(&[], None), None);
    }

    async fn node(tag: &str, policy: &str, free: Arc<AtomicU64>) -> (Arc<Node>, Layout) {
        node_with(tag, policy, free, |_| {}).await
    }

    async fn node_with(tag: &str, policy: &str, free: Arc<AtomicU64>, tweak: impl FnOnce(&mut super::super::NodeOptions)) -> (Arc<Node>, Layout) {
        let d = crate::util::temp_dir(tag);
        let layout = Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        std::fs::write(layout.policy(), format!("availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\nmax_parallel = 4\n{policy}")).unwrap();
        crate::identity::write_pin(&layout.pin(), &crate::identity::Pin::for_test("n")).unwrap();
        let mut o = super::super::NodeOptions::new(layout.clone());
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.cancel_grace = Duration::from_millis(200);
        o.wall = Some(Wall::None { why: "t".into() });
        // The guard loop isn't spawned here (passes are called by hand);
        // this paces the finish retries.
        o.disk_poll = Duration::from_millis(50);
        o.disk_free = Some(Arc::new(move || free.load(Ordering::SeqCst)));
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
        tweak(&mut o);
        (Node::open(o).await.unwrap(), layout)
    }

    fn put(p: &Path, bytes: usize) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, vec![1u8; bytes]).unwrap();
    }

    fn sleeper(n: &Arc<Node>, id: &str) {
        let mut a = crate::ledger::tests::assign(id, 1);
        a.plan.argv = vec!["/bin/sleep".into(), "30".into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.on_assign(&n.owner(), a), Some((id.to_string(), 1)));
    }

    /// The job-end strip has run on `dir`: nothing is left but what a job
    /// end keeps (or there is no dir). Not "`tmp` is gone": the strip
    /// removes entries in directory order, so `tmp` can go while `target`
    /// and `cache` are still being removed (64 test threads under load).
    fn stripped(dir: &Path) -> bool {
        match std::fs::read_dir(dir) {
            Ok(rd) => rd.flatten().all(|e| JOB_END_KEEP.iter().any(|k| e.file_name() == *k)),
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
    }

    async fn ended(n: &Arc<Node>, id: &str) -> crate::ledger::Row {
        let t0 = std::time::Instant::now();
        loop {
            let r = n.owner().ledger.lock().unwrap().get(id, 1).unwrap().unwrap();
            if r.state.is_terminal() && !n.running_ids().contains(&id.to_string()) && stripped(&n.layout().job_dir(id, 1)) {
                return r;
            }
            if t0.elapsed() >= Duration::from_secs(20) {
                let left: Vec<String> = std::fs::read_dir(n.layout().job_dir(id, 1)).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
                panic!("{id} never ended and stripped: {:?}, dir holds {left:?}", r.state);
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// (a) An ended job's dir keeps only its `home` and journal: the
    /// job-private target, tmp and caches go when it ends.
    #[tokio::test]
    async fn a_job_dir_loses_its_target_when_the_job_ends() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-end", "disk_floor_gb = 0\n", free).await;
        let mut a = crate::ledger::tests::assign("big", 1);
        a.plan.argv = vec!["/bin/sh".into(), "-c".into(), "mkdir -p target/debug cache && head -c 65536 /dev/zero > target/debug/app && echo hi > cache/x && echo mine > \"$HOME/note\" && echo done".into()];
        // A declared output in the folder the strip takes: it's collected
        // (kept outside the job dir) before anything is removed.
        a.plan.artifacts = vec!["cache/x".into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.on_assign(&n.owner(), a), Some(("big".into(), 1)));
        let r = ended(&n, "big").await;
        assert_eq!(r.state, JobState::Done, "{r:?}");
        let kept = r.outputs.as_ref().map(|o| o.artifacts.iter().map(|x| x.name.clone()).collect::<Vec<_>>()).unwrap_or_default();
        assert_eq!(kept, vec!["cache/x".to_string()], "{:?}", r.outputs);
        let copy = crate::artifacts::dir(&n.owner().paths.artifacts(), "big", 1);
        assert_eq!(std::fs::read_to_string(copy.join("cache/x")).unwrap(), "hi\n", "the kept copy survives the strip");
        let dir = layout.job_dir("big", 1);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, vec!["home".to_string(), "log".to_string()], "only home and the journal stay");
        assert_eq!(std::fs::read_to_string(dir.join("home/note")).unwrap(), "mine\n");
        let log = std::fs::read(dir.join("log")).unwrap();
        assert!(log.windows(4).any(|w| w == b"done"), "the journal is kept");
    }

    /// (b) A warm slot over the cap (half the disk budget) is evicted when
    /// its job ends; one under it stays warm.
    #[tokio::test]
    async fn a_warm_slot_over_the_cap_is_evicted_and_one_under_stays() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-warm", "disk_floor_gb = 0\n", free).await;
        let pc = layout.project_cache("pk1");
        put(&pc.join("target-1/debug/app"), 64 << 10);
        put(&pc.join("target-2/debug/app"), 64 << 10);
        // Sizes as a job end would have measured them (real bytes would be
        // 100 GB of files).
        n.slot_use.lock().unwrap().insert(pc.join("target-1"), SlotUse { bytes: 100 * GIB, used_at: 10, capped: false });
        n.slot_use.lock().unwrap().insert(pc.join("target-2"), SlotUse { bytes: 10 * GIB, used_at: 5, capped: false });
        // Default budget 150 GB → cap 75 GB: target-1 (100 GB) alone is over.
        let gone = n.trim_warm_slots().await;
        assert_eq!(gone.iter().map(|(d, _)| d.clone()).collect::<Vec<_>>(), vec![pc.join("target-1")]);
        assert!(!pc.join("target-1").exists() && pc.join("target-2").exists(), "the slot under the cap stays warm");
        assert!(std::fs::read_dir(&pc).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(EVICTED_PREFIX)), "no leftovers");
        // Together over the cap: the least recently used goes first.
        put(&pc.join("target-3/debug/app"), 64 << 10);
        n.slot_use.lock().unwrap().insert(pc.join("target-3"), SlotUse { bytes: 70 * GIB, used_at: 20, capped: false });
        let gone = n.trim_warm_slots().await;
        assert_eq!(gone.iter().map(|(d, _)| d.clone()).collect::<Vec<_>>(), vec![pc.join("target-2")], "80 GB > 75: the older slot goes");
        assert!(pc.join("target-3").exists());
        // A busy slot is never evicted.
        n.slot_use.lock().unwrap().insert(pc.join("target-3"), SlotUse { bytes: 200 * GIB, used_at: 20, capped: false });
        let leases: Vec<_> = (1..=3).map(|_| n.slots.lock().unwrap().lease(&pc, "pk1", 3, "c", layout.job_dir("x", 1).join("target"))).collect();
        assert!(leases.iter().any(|l| l.slot == Some(3)), "{leases:?}");
        assert!(n.trim_warm_slots().await.is_empty(), "held by a job");
        assert!(pc.join("target-3").exists());
    }

    /// Review A-disk 1: links a job planted are never followed. A slot or
    /// project that is a link isn't a slot (nothing it points at is
    /// evicted), and stripping a job dir removes a link as a link.
    #[tokio::test]
    async fn cleanup_never_follows_a_planted_link() {
        let free = Arc::new(AtomicU64::new(40 * GIB));
        let (n, layout) = node("disk-links", "disk_floor_gb = 50\n", free).await;
        let elsewhere = layout.home.parent().unwrap().join("elsewhere");
        put(&elsewhere.join("pk/target-1/keep"), 10);
        put(&elsewhere.join("job/keep"), 10);
        let pc = layout.project_cache("pk1");
        std::fs::create_dir_all(&pc).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("pk/target-1"), pc.join("target-2")).unwrap();
        std::os::unix::fs::symlink(elsewhere.join("pk"), layout.home.join("cache/pk2")).unwrap();
        assert!(n.idle_slots().is_empty(), "links aren't slots");
        assert!(n.disk_guard_pass().await.is_empty());
        assert!(n.gc_slots(n.now() + 1).is_empty());
        assert!(elsewhere.join("pk/target-1/keep").exists(), "nothing behind a link is evicted");
        // A job dir whose `target` is a link: the link goes, not its target.
        let dir = layout.job_dir("j", 1);
        put(&dir.join("log"), 1);
        std::os::unix::fs::symlink(elsewhere.join("job"), dir.join("target")).unwrap();
        assert_eq!(n.strip_job_dir(&n.owner(), &dir, None, JOB_END_KEEP).await, 1);
        // Live units from systemctl's list (review round 2, item 4).
        let listed = "k2job-j1-g1.service loaded active running K2 compute job k2job-j1-g1\n\
                      ● k2job-j2-g1.service loaded failed failed K2 compute job\n\
                      k2job-t1-0123456789abcdef.service loaded deactivating stop-sigterm K2\n\
                      k2job-selftest-1-0.service loaded active running x\n\
                      k2job-j3-g1.service loaded inactive dead K2\n";
        assert_eq!(parse_live_units(listed), vec!["k2job-j1-g1.service".to_string(), "k2job-t1-0123456789abcdef.service".to_string()]);
        assert!(std::fs::symlink_metadata(dir.join("target")).is_err() && elsewhere.join("job/keep").exists());
        // A job dir that is itself a link is left alone.
        std::os::unix::fs::symlink(elsewhere.join("job"), layout.job_dir("k", 1)).unwrap();
        assert_eq!(n.strip_job_dir(&n.owner(), &layout.job_dir("k", 1), None, &[]).await, 0);
        assert!(elsewhere.join("job/keep").exists());
    }

    /// Review A-disk 2: a job id that isn't a safe folder name is refused
    /// when it arrives: no ledger row, no folder, nothing for cleanup to
    /// walk out of the slot with.
    #[tokio::test]
    async fn a_job_id_that_isnt_folder_safe_is_refused_at_arrival() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-ids", "disk_floor_gb = 0\n", free).await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        n.owner().hub.attach(tx);
        let long = "a".repeat(65);
        for id in ["../x", "a/b", long.as_str()] {
            let mut a = crate::ledger::tests::assign(id, 1);
            a.plan.argv = vec!["/bin/sh".into(), "-c".into(), "exit 0".into()];
            a.fence.plan_digest = a.plan.digest().unwrap();
            assert!(a.consistent(), "only the id is wrong");
            assert_eq!(n.on_assign(&n.owner(), a), None, "{id}");
            assert!(n.owner().ledger.lock().unwrap().get(id, 1).unwrap().is_none(), "{id}: no row");
            let f = rx.recv().await.unwrap();
            assert!(matches!(&f, k2_node_proto::frames::Frame::State(s) if s.reason.as_deref() == Some("bad_job_id") && s.state == JobState::Failed), "{f:?}");
        }
        assert!(!layout.home.join("x-g1").exists() && !layout.job_dir("a", 1).exists());
        assert_eq!(std::fs::read_dir(layout.home.join("jobs")).map(|d| d.count()).unwrap_or(0), 0, "no job folder at all");
        // The longest safe id still runs.
        let ok = "b".repeat(64);
        let mut a = crate::ledger::tests::assign(&ok, 1);
        a.plan.argv = vec!["/bin/sh".into(), "-c".into(), "exit 0".into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.on_assign(&n.owner(), a), Some((ok.clone(), 1)));
    }

    /// Review A-disk 3: under the floor, the server furthest over its disk
    /// share loses its newest job first, not whoever started last; with
    /// nobody over, the newest job on the node. (Budget scaled: 1 "GB" =
    /// 1 MiB, so a 4 MiB file is over a 1 GB share.)
    #[tokio::test]
    async fn under_the_floor_the_server_over_its_share_pays_first() {
        use k2_node_proto::share::{Network, ServersFile, ShareLimits, Trust};
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-share", "disk_floor_gb = 50\n", free.clone()).await;
        let mut f = ServersFile::new(&"a".repeat(64), "o", ShareLimits::owner(2, 8, 16, 100, Network::On), 8, 1, "local:t");
        for slot in [1u8, 2] {
            let mut e = f.servers[0].clone();
            e.slot = slot;
            e.label = format!("s{slot}");
            e.fp_prefix = format!("{:016x}", slot);
            e.trust = Trust::Own;
            e.set_limits(&ShareLimits::new_server(Trust::Own, false));
            e.disk_gb = 1;
            f.servers.push(e);
        }
        std::fs::write(layout.config.join(k2_node_proto::share::SERVERS_FILE), toml::to_string(&f).unwrap()).unwrap();
        let mut tens = Vec::new();
        for slot in [1u8, 2] {
            layout.tenant(slot).ensure_state().unwrap();
            crate::identity::write_pin(&layout.tenant(slot).pin(), &crate::identity::Pin::for_test("n")).unwrap();
            tens.push(n.add_tenant(slot).await.unwrap());
        }
        let mut sessions = Vec::new();
        for s in [0u8, 1, 2] {
            let limits = ShareLimits { max_running: 2, ..ShareLimits::new_server(Trust::Own, false) };
            n.fairq.set_share(s, Some(crate::fairq::ShareInfo { label: format!("s{s}"), limits, status: k2_node_proto::share::ServerStatus::Active }));
            n.fairq.set_protocol(s, Some(3));
        }
        for t in &tens {
            let (tx, rx) = tokio::sync::mpsc::channel(256);
            t.hub.attach(tx);
            sessions.push(rx);
        }
        let start = |t: &Arc<Tenant>, id: &str| {
            let mut a = crate::ledger::tests::assign(id, 1);
            a.plan.argv = vec!["/bin/sleep".into(), "30".into()];
            a.fence.plan_digest = a.plan.digest().unwrap();
            assert_eq!(n.on_assign(t, a), Some((id.to_string(), 1)));
            n.fairq.tick(&n);
        };
        // Slot 1 starts first and is over its share; slot 2 starts last.
        start(&tens[0], "one");
        tokio::time::sleep(Duration::from_millis(100)).await;
        start(&tens[1], "two");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(n.running_by_tenant().values().map(|v| v.len()).sum::<usize>(), 2, "{:?}", n.running_by_tenant());
        put(&layout.tenant(1).cache().join("big"), 4 << 20);
        let budget = |gb: u32| u64::from(gb) << 20;
        free.store(40 * GIB, Ordering::SeqCst);
        assert_eq!(n.disk_guard_pass_with(budget).await, vec![(1u8, "one".to_string())], "the server over its share, not the newest job");
        let t0 = std::time::Instant::now();
        while n.running_by_tenant().get(&1).is_some_and(|v| !v.is_empty()) {
            assert!(t0.elapsed() < Duration::from_secs(20));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let r = tens[0].ledger.lock().unwrap().get("one", 1).unwrap().unwrap();
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Failed, Some(refusal::DISK_LOW)));
        // Nobody over (slot 1 has nothing running).
        assert_eq!(n.furthest_over_share(budget).await, None);
        // Review B F1: slot 2 hides data below the walk's depth cap: its
        // few bytes count as furthest over.
        let mut deep = layout.tenant(2).cache().join("hide");
        for _ in 0..(super::super::run::WALK_MAX_DEPTH + 4) {
            deep = deep.join("d");
        }
        put(&deep.join("blob"), 10);
        assert_eq!(n.furthest_over_share(budget).await, Some((2u8, u64::MAX)), "a capped walk is over");
        assert!(n.tenant_over_disk_with(&tens[1], budget), "the V74 scan agrees");
        assert_eq!(n.disk_guard_pass_with(budget).await, vec![(2u8, "two".to_string())]);
        n.stop_all(JobState::Cancelled, "test_over");
    }

    /// A tenant over its share loses its coldest idle data first and only
    /// what it takes; never a slot in use, never another tenant's.
    #[tokio::test]
    async fn a_tenant_over_its_share_loses_its_own_coldest_idle_data_first() {
        use k2_node_proto::share::{Network, ServersFile, ShareLimits, Trust};
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-tenant-share", "disk_floor_gb = 0\n", free).await;
        let mut f = ServersFile::new(&"a".repeat(64), "o", ShareLimits::owner(2, 8, 16, 100, Network::On), 8, 1, "local:t");
        for slot in [1u8, 2] {
            let mut e = f.servers[0].clone();
            e.slot = slot;
            e.label = format!("s{slot}");
            e.fp_prefix = format!("{:016x}", slot);
            e.trust = Trust::Team;
            e.set_limits(&ShareLimits::new_server(Trust::Team, false));
            e.disk_gb = 1;
            f.servers.push(e);
        }
        std::fs::write(layout.config.join(k2_node_proto::share::SERVERS_FILE), toml::to_string(&f).unwrap()).unwrap();
        let mut tens = Vec::new();
        for slot in [1u8, 2] {
            layout.tenant(slot).ensure_state().unwrap();
            crate::identity::write_pin(&layout.tenant(slot).pin(), &crate::identity::Pin::for_test("n")).unwrap();
            tens.push(n.add_tenant(slot).await.unwrap());
        }
        const MIB: usize = 1 << 20;
        // Both tenants hold the same shape; only slot 1 is passed.
        for slot in [1u8, 2] {
            let c = layout.tenant(slot).cache();
            put(&c.join("pa/target-1/x"), 3 * MIB); // coldest idle
            put(&c.join("pc/target-1/x"), MIB); // recent, idle: stays
            put(&c.join("pd/target-1/x"), MIB); // coldest of all, in use
        }
        let t1 = &tens[0];
        let c1 = layout.tenant(1).cache();
        // A job cache a bit warmer than `pa`.
        let ws = k2_node_proto::cache::ws_key(&"f".repeat(64), "w");
        put(&t1.paths.job_cache(&ws, "old").join("x"), 3 * MIB);
        super::super::job_cache::write_meta(&t1.paths.job_cache_ws(&ws), "old", &super::super::job_cache::Meta { uid: None, used_at: 15, bytes: 3 << 20 }).unwrap();
        for (d, used_at) in [(c1.join("pa/target-1"), 10), (c1.join("pc/target-1"), 900), (c1.join("pd/target-1"), 1)] {
            let bytes = if d.ends_with("pa/target-1") { 3 << 20 } else { 1 << 20 };
            n.slot_use.lock().unwrap().insert(d, SlotUse { bytes, used_at, capped: false });
        }
        // Another tenant's slot is the coldest on the node: still not ours.
        n.slot_use.lock().unwrap().insert(layout.tenant(2).cache().join("pa/target-1"), SlotUse { bytes: 3 << 20, used_at: 0, capped: false });
        n.slots.lock().unwrap().mark_busy("pd", 1);
        // Share 4 MiB ("1 GB" = 4 MiB): 8 MiB held, the two coldest go.
        let budget = |gb: u32| u64::from(gb) << 22;
        assert!(!n.tenant_share_pass(t1, budget).await, "back under its share");
        assert!(!c1.join("pa/target-1").exists(), "coldest warm slot went");
        assert!(!t1.paths.job_cache(&ws, "old").exists(), "next coldest (a job cache) went");
        assert!(c1.join("pc/target-1/x").exists(), "recent slot stays: under the share already");
        assert!(c1.join("pd/target-1/x").exists(), "a slot in use is never touched");
        let c2 = layout.tenant(2).cache();
        assert!(c2.join("pa/target-1/x").exists() && c2.join("pc/target-1/x").exists(), "another tenant's data is never touched");
        // The report line, and what `get` reads back for this job's window.
        let ev = n.evicted_since(1, 0);
        assert_eq!(ev, Evicted { warm: 1, caches: 1, job_dirs: 0, project_caches: 0, bytes: 6 << 20 });
        assert_eq!(ev.line().unwrap(), "evicted 1 warm slot and 1 job cache, 0.0 GiB, to fit this server's disk share on the node");
        assert_eq!(n.evicted_since(1, n.now() + 10), Evicted::default(), "only since the job started");
        assert!(n.tenant_disk_used(1).unwrap() <= 4 << 20, "the measure the offer carries");
        assert_eq!(n.tenant_disk_used(2), None, "slot 2 hasn't been measured");
        // A share nothing idle can reach: nothing goes.
        let tiny = |_gb: u32| 1u64;
        assert!(n.tenant_share_pass(t1, tiny).await, "still over");
        assert!(c1.join("pc/target-1/x").exists(), "eviction that can't help doesn't happen");
    }

    #[test]
    fn eviction_picks_coldest_first_and_only_what_it_takes() {
        let c = |bytes: u64, used_at: i64| Cold { bytes, used_at };
        let cold = [c(10, 30), c(10, 10), c(10, 20)];
        assert_eq!(coldest_to_evict(&cold, 100, 100), Vec::<usize>::new(), "at the share: nothing");
        assert_eq!(coldest_to_evict(&cold, 105, 100), vec![1], "just enough");
        assert_eq!(coldest_to_evict(&cold, 115, 100), vec![1, 2], "coldest first");
        assert_eq!(coldest_to_evict(&cold, 130, 100), vec![1, 2, 0]);
        // Even all of it wouldn't fit: the job itself is over; keep the caches.
        assert_eq!(coldest_to_evict(&cold, 131, 100), Vec::<usize>::new());
    }

    /// The failure says the share, what was used, what went, and when the
    /// job alone is over it.
    #[test]
    fn the_tenant_disk_full_detail_says_what_happened() {
        let d = tenant_disk_full_detail(40 << 30, 312 << 30, 300 << 30, &Evicted { warm: 2, caches: 1, job_dirs: 0, project_caches: 0, bytes: 12 << 30 });
        assert!(d.contains("share on the node is 40 GiB"), "{d}");
        assert!(d.contains("held 312 GiB") && d.contains("300 GiB of it this job's"), "{d}");
        assert!(d.contains("evicted 2 warm slots and 1 job cache, 12 GiB first"), "{d}");
        assert!(d.contains("the job itself is over the share"), "{d}");
        let d = tenant_disk_full_detail(40 << 30, 41 << 30, 5 << 30, &Evicted::default());
        assert!(d.contains("nothing was evicted") && d.contains("other running jobs"), "{d}");
        assert!(!d.contains("the job itself is over"), "{d}");
    }

    /// The walk's caps are reported, not hidden (review B F1).
    #[test]
    fn a_walk_says_when_it_hit_its_cap() {
        let d = crate::util::temp_dir("walk-cap");
        put(&d.join("a/b/c"), 4096);
        let (bytes, capped) = super::super::run::disk_usage_walk(&d);
        assert!(bytes >= 4096 && !capped);
        let mut deep = d.join("x");
        for _ in 0..(super::super::run::WALK_MAX_DEPTH + 1) {
            deep = deep.join("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        assert!(super::super::run::disk_usage_walk(&d).1, "past 256 levels");
    }

    /// Review B F5: a project key that isn't a safe folder name is refused
    /// when it arrives, like a bad job id (it names the mirror and caches
    /// the janitor and cleanup run git and deletes on).
    #[tokio::test]
    async fn a_project_key_that_isnt_folder_safe_is_refused_at_arrival() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-keys", "disk_floor_gb = 0\n", free).await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        n.owner().hub.attach(tx);
        for (i, key) in ["../other", "a/b", "", &"k".repeat(129)].into_iter().enumerate() {
            let id = format!("pk{i}");
            let mut a = crate::ledger::tests::assign(&id, 1);
            a.plan.src = Some(k2_node_proto::frames::Src { project_key: key.to_string(), remote_url: None, commit: "a".repeat(40), dirty: None, slots: 1, cold_slot: false });
            a.fence.plan_digest = a.plan.digest().unwrap();
            assert!(a.consistent() && a.job_id_ok(), "only the key is wrong");
            assert_eq!(n.on_assign(&n.owner(), a), None, "{key:?}");
            assert!(n.owner().ledger.lock().unwrap().get(&id, 1).unwrap().is_none(), "{key:?}: no row");
            let f = rx.recv().await.unwrap();
            assert!(matches!(&f, k2_node_proto::frames::Frame::State(s) if s.reason.as_deref() == Some("bad_project_key")), "{f:?}");
        }
        assert!(!layout.home.join("repos").join("..").join("other.git").exists());
        assert_eq!(std::fs::read_dir(layout.home.join("jobs")).map(|d| d.count()).unwrap_or(0), 0, "no job folder at all");
    }

    /// Review C L2: a row queued before the arrival checks (an older hold
    /// build) is checked again when the queue starts it: it ends
    /// cancelled with the reason, never reaching a folder.
    #[tokio::test]
    async fn a_queued_row_with_a_bad_id_or_key_is_refused_when_it_starts() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-queued", "disk_floor_gb = 0\n", free).await;
        let owner = n.owner();
        let mut bad_key = crate::ledger::tests::assign("okid", 1);
        bad_key.plan.src = Some(k2_node_proto::frames::Src { project_key: "../other".into(), remote_url: None, commit: "a".repeat(40), dirty: None, slots: 1, cold_slot: false });
        bad_key.fence.plan_digest = bad_key.plan.digest().unwrap();
        for (a, why) in [(crate::ledger::tests::assign("../x", 1), "bad_job_id"), (bad_key, "bad_project_key")] {
            let id = a.fence.job_id.clone();
            owner.ledger.lock().unwrap().insert_queued(&a, &*n.opts.clock).unwrap();
            let row = owner.ledger.lock().unwrap().get(&id, 1).unwrap().unwrap();
            assert!(!n.start_queued(&owner, &row), "{id}");
            let r = owner.ledger.lock().unwrap().get(&id, 1).unwrap().unwrap();
            assert_eq!((r.state, r.reason.as_deref()), (JobState::Cancelled, Some(why)), "{id}");
            assert!(r.receipt.is_some(), "an unrun receipt, as for any queued end");
        }
        assert!(n.running_ids().is_empty());
        assert_eq!(std::fs::read_dir(layout.home.join("jobs")).map(|d| d.count()).unwrap_or(0), 0, "no job folder at all");
    }

    /// (c) Under the floor the guard reclaims first (ended job dirs, idle
    /// warm slots) and stops a running job (`failed / disk_low`) only when
    /// that wasn't enough: the newest first, one a pass. Above the floor
    /// plus the margin it does nothing.
    #[tokio::test]
    async fn the_guard_reclaims_then_stops_the_newest_job_under_the_floor() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-guard", "disk_floor_gb = 50\n", free.clone()).await;
        // An ended job's leftovers (before this build) and an idle slot.
        let old = layout.job_dir("old", 1);
        put(&old.join("target/debug/app"), 4096);
        put(&old.join("home/x"), 10);
        put(&old.join("log"), 10);
        {
            let owner = n.owner();
            let l = owner.ledger.lock().unwrap();
            l.insert(&crate::ledger::tests::assign("old", 1), &*n.opts.clock).unwrap();
            l.finish("old", 1, JobState::Done, None, None, None, 0, n.now()).unwrap();
        }
        let pc = layout.project_cache("pk1");
        put(&pc.join("target-1/debug/app"), 4096);
        sleeper(&n, "a");
        sleeper(&n, "b");
        n.fairq.tick(&n);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(n.disk_guard_pass().await.is_empty(), "plenty free");
        assert!(old.join("target").exists() && pc.join("target-1").exists(), "nothing touched above floor + margin");
        // Inside the margin: reclaim, no stop.
        free.store(55 * GIB, Ordering::SeqCst);
        assert!(n.disk_guard_pass().await.is_empty(), "above the floor: no job stops");
        assert!(!old.join("target").exists() && !old.join("home").exists(), "the ended job's dir is stripped");
        assert!(old.join("log").exists(), "its journal stays");
        assert!(!pc.join("target-1").exists(), "the idle warm slot is evicted");
        assert_eq!(n.running_ids().len(), 2);
        // Under the floor with nothing left to reclaim: the newest stops.
        free.store(40 * GIB, Ordering::SeqCst);
        assert_eq!(n.disk_guard_pass().await, vec![(0u8, "b".to_string())]);
        let r = ended(&n, "b").await;
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Failed, Some(refusal::DISK_LOW)));
        assert!(r.detail.as_deref().is_some_and(|d| d.contains("floor")), "{:?}", r.detail);
        assert_eq!(n.disk_guard_pass().await, vec![(0u8, "a".to_string())], "still low: the next one");
        let r = ended(&n, "a").await;
        assert_eq!(r.reason.as_deref(), Some(refusal::DISK_LOW));
        // New work is refused under the floor (admission, unchanged).
        let mut c = crate::ledger::tests::assign("c", 1);
        c.plan.argv = vec!["/bin/true".into()];
        assert_eq!(n.assign_refusal(&n.owner(), &c).map(|r| r.code), Some(refusal::DISK_LOW.to_string()));
    }

    /// G5 end to end: the newest running job is a gate (a release build);
    /// under the floor the older plain jobs stop first, the gate last.
    #[tokio::test]
    async fn the_guard_stops_plain_jobs_before_the_newest_gate_job() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, _layout) = node("disk-gate", "disk_floor_gb = 50\n", free.clone()).await;
        sleeper(&n, "a");
        sleeper(&n, "b");
        let mut g = crate::ledger::tests::assign("g", 1);
        g.plan.argv = vec!["/bin/sleep".into(), "30".into()];
        g.plan.class = Some(k2_node_proto::share::JobClass::Gate);
        g.fence.plan_digest = g.plan.digest().unwrap();
        assert_eq!(n.on_assign(&n.owner(), g), Some(("g".to_string(), 1)));
        n.fairq.tick(&n);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(n.running_ids().len(), 3);
        free.store(40 * GIB, Ordering::SeqCst);
        assert_eq!(n.disk_guard_pass().await, vec![(0u8, "b".to_string())], "the newest plain job, not the gate");
        ended(&n, "b").await;
        assert_eq!(n.disk_guard_pass().await, vec![(0u8, "a".to_string())]);
        ended(&n, "a").await;
        assert_eq!(n.disk_guard_pass().await, vec![(0u8, "g".to_string())], "only the gate left");
        let r = ended(&n, "g").await;
        assert_eq!(r.reason.as_deref(), Some(refusal::DISK_LOW));
    }

    /// (d) A ledger finish that fails (a full disk) is retried until it
    /// lands: the job never stays `running` once its process is gone.
    #[tokio::test]
    async fn a_failed_ledger_finish_is_retried_until_the_job_is_ended() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, _layout) = node("disk-finish", "disk_floor_gb = 0\n", free).await;
        let id = super::super::run::tests::FINISH_FAILS_JOB;
        super::super::run::tests::FINISH_FAILS.store(3, Ordering::SeqCst);
        let mut a = crate::ledger::tests::assign(id, 1);
        a.plan.argv = vec!["/bin/sh".into(), "-c".into(), "exit 0".into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        n.owner().hub.attach(tx);
        assert_eq!(n.on_assign(&n.owner(), a), Some((id.into(), 1)));
        // The server hears the end from memory while the row can't be
        // written (rig4: a full disk kept two jobs `running` for hours).
        let t0 = std::time::Instant::now();
        loop {
            let f = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("a frame").expect("the hub");
            if let k2_node_proto::frames::Frame::State(s) = f {
                if s.job_id == id && s.state == JobState::Done {
                    let row = n.owner().ledger.lock().unwrap().get(id, 1).unwrap().unwrap();
                    assert!(!row.state.is_terminal(), "told before the row landed: {row:?}");
                    break;
                }
            }
            assert!(t0.elapsed() < Duration::from_secs(20));
        }
        assert!(n.running_ids().contains(&id.to_string()), "it keeps its place until the row lands");
        let r = ended(&n, id).await;
        assert_eq!(r.state, JobState::Done, "{:?} {:?}", r.reason, r.detail);
        assert!(r.receipt.is_some(), "the receipt landed with it");
        assert_eq!(super::super::run::tests::FINISH_FAILS.load(Ordering::SeqCst), 0, "every injected failure was retried");
    }

    #[test]
    fn finish_retries_back_off_to_five_minutes() {
        let b = Duration::from_secs(10);
        let waits: Vec<u64> = (1..=8).map(|n| super::super::run::finish_backoff(b, n).as_secs()).collect();
        assert_eq!(waits, vec![10, 20, 40, 80, 160, 300, 300, 300]);
        assert_eq!(super::super::run::finish_backoff(b, u32::MAX), Duration::from_secs(300));
    }

    /// A row a lost runner left `running` (a 0.46.2 full-disk finish, or a
    /// task that died): no process, but it held a slot and showed
    /// `running` for hours (rig4, 2026-10-21). A cancel records its end
    /// as cancelled, with a receipt, and frees its place.
    #[tokio::test]
    async fn a_cancel_ends_a_job_whose_runner_is_gone() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-orphan", "disk_floor_gb = 0\n", free).await;
        let owner = n.owner();
        let mut j = crate::journal::JournalWriter::create(&owner.paths.journal("lost", 1), 1 << 20).unwrap_or_else(|_| {
            std::fs::create_dir_all(layout.job_dir("lost", 1)).unwrap();
            crate::journal::JournalWriter::create(&owner.paths.journal("lost", 1), 1 << 20).unwrap()
        });
        j.append(k2_node_proto::frames::LogStream::Out, b"half a build\n").unwrap();
        drop(j);
        {
            let l = owner.ledger.lock().unwrap();
            l.insert(&crate::ledger::tests::assign("lost", 1), &*n.opts.clock).unwrap();
            l.set_running("lost", 1, 4242, None, n.now()).unwrap();
        }
        // Never a queued row or one only just taken off the queue.
        {
            let l = owner.ledger.lock().unwrap();
            l.insert_queued(&crate::ledger::tests::assign("waiting", 1), &*n.opts.clock).unwrap();
            l.insert(&crate::ledger::tests::assign("dequeued", 1), &*n.opts.clock).unwrap();
        }
        assert!(!n.finish_if_orphan(&owner, "waiting", 1, JobState::Cancelled, "x", "x"));
        assert!(!n.finish_if_orphan(&owner, "dequeued", 1, JobState::Cancelled, "x", "x"));
        n.cancel(&owner, "lost", 1, "cancelled");
        let r = ended(&n, "lost").await;
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Cancelled, Some("cancelled")));
        assert!(r.receipt.is_some(), "a receipt, as for any end");
        assert!(r.log_seq >= 2, "the journal carried on: {}", r.log_seq);
        assert!(n.running_ids().is_empty(), "its place is free");
        let l = owner.ledger.lock().unwrap();
        assert_eq!(l.get("waiting", 1).unwrap().unwrap().state, JobState::Queued);
        assert!(!l.get("dequeued", 1).unwrap().unwrap().state.is_terminal());
    }

    /// Review B F2: a sweep that loses the race with the runner (it read
    /// the row before the runner's end landed) never rewrites that end:
    /// the orphan check backs out, and a second end that slips through
    /// writes nothing (the runner's state and its one receipt stand) and
    /// tells the server nothing.
    #[tokio::test]
    async fn a_sweep_that_races_a_real_finish_leaves_the_runners_end() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, _layout) = node("disk-race", "disk_floor_gb = 0\n", free).await;
        let owner = n.owner();
        let mut a = crate::ledger::tests::assign("r", 1);
        a.plan.argv = vec!["/bin/sh".into(), "-c".into(), "exit 0".into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.on_assign(&owner, a.clone()), Some(("r".into(), 1)));
        let first = ended(&n, "r").await;
        assert_eq!(first.state, JobState::Done);
        let receipt = serde_json::to_string(first.receipt.as_ref().expect("the runner's receipt")).unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        owner.hub.attach(tx);
        // The orphan check, after the runner's end landed: backs out.
        assert!(!n.finish_if_orphan(&owner, "r", 1, JobState::Failed, super::super::assign::NODE_LOST_JOB, "x"));
        assert!(n.running_ids().is_empty(), "no placeholder left behind");
        // A second end that got past the checks anyway.
        n.finish_job(&owner, &a, None, JobState::Failed, Some(super::super::assign::NODE_LOST_JOB), Some("x"), None, None, None, None, None).await;
        let r = owner.ledger.lock().unwrap().get("r", 1).unwrap().unwrap();
        assert_eq!((r.state, r.reason.as_deref(), r.ended_at), (JobState::Done, None, first.ended_at), "the runner's end stands");
        assert_eq!(serde_json::to_string(r.receipt.as_ref().unwrap()).unwrap(), receipt, "one receipt: the runner's");
        while let Ok(f) = rx.try_recv() {
            let about_r = matches!(&f, k2_node_proto::frames::Frame::State(s) if s.job_id == "r") || matches!(&f, k2_node_proto::frames::Frame::Receipt(x) if x.job_id == "r");
            assert!(!about_r, "nothing sent for the losing end: {f:?}");
        }
        assert!(n.running_ids().is_empty());
    }

    /// The same without a cancel: the guard loop's sweep ends a lost
    /// job `failed / node_lost_job`, once; a live job is never touched.
    #[tokio::test]
    async fn the_sweep_ends_a_lost_job_and_leaves_live_ones() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, _layout) = node("disk-sweep", "disk_floor_gb = 0\n", free).await;
        let owner = n.owner();
        {
            let l = owner.ledger.lock().unwrap();
            l.insert(&crate::ledger::tests::assign("lost", 1), &*n.opts.clock).unwrap();
            l.set_running("lost", 1, 4242, None, n.now()).unwrap();
        }
        sleeper(&n, "live");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(n.reap_orphans(), 1);
        assert_eq!(n.reap_orphans(), 0, "once");
        let r = ended(&n, "lost").await;
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Failed, Some(super::super::assign::NODE_LOST_JOB)));
        assert!(!owner.ledger.lock().unwrap().get("live", 1).unwrap().unwrap().state.is_terminal(), "the live job runs on");
        n.stop_all(JobState::Cancelled, "test_over");
    }

    const MIB: usize = 1 << 20;

    async fn wait_until(what: &str, f: impl Fn() -> bool) {
        let t0 = std::time::Instant::now();
        while !f() {
            assert!(t0.elapsed() < Duration::from_secs(20), "never happened: {what}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn no_evicted_left(pc: &Path) -> bool {
        std::fs::read_dir(pc).map(|rd| rd.flatten().all(|e| !e.file_name().to_string_lossy().starts_with(EVICTED_PREFIX))).unwrap_or(true)
    }

    /// Shrink the node's disk budget (tests write MiB, not GiB): 8 MiB, so
    /// the warm cap is 4 MiB.
    fn small_budget(n: &Arc<Node>) {
        n.local.lock().unwrap().policy.disk_budget_bytes = 8 << 20;
    }

    /// The pace of walks over a held slot: 20 times the last walk (60 s to
    /// 10 min), sooner when free disk drops by more than the slot's room
    /// left under the budget, but never sooner than 5 walks' time.
    #[test]
    fn a_held_slot_is_walked_at_a_bounded_pace() {
        assert_eq!(measure_gap(Duration::from_millis(100)), Duration::from_secs(60));
        assert_eq!(measure_gap(Duration::from_secs(6)), Duration::from_secs(120));
        assert_eq!(measure_gap(Duration::from_secs(60)), Duration::from_secs(600));
        let now = Instant::now();
        let later = |s: u64| now + Duration::from_secs(s);
        assert!(measure_due(None, now, 0, 200 * GIB), "never walked: now");
        let m = Measured { at: now, took: Duration::from_secs(2), bytes: 150 * GIB, free: 300 * GIB, capped: false };
        assert!(!measure_due(Some(&m), later(30), 300 * GIB, 200 * GIB), "inside its gap");
        assert!(measure_due(Some(&m), later(60), 300 * GIB, 200 * GIB), "its gap is up");
        // 60 GiB gone from the disk, 50 GiB of room left under the budget.
        assert!(measure_due(Some(&m), later(10), 240 * GIB, 200 * GIB), "the disk dropped by more than its room");
        assert!(!measure_due(Some(&m), later(5), 240 * GIB, 200 * GIB), "but not within 5 walks' time");
        assert!(!measure_due(Some(&m), later(10), 260 * GIB, 200 * GIB), "40 GiB gone is inside its room");
    }

    /// Rule 1: a slot over the warm cap is never handed to a job. Alone
    /// over, the leased slot goes; together over, idle slots go first,
    /// and the leased one only when the rest is in use.
    #[tokio::test]
    async fn a_slot_over_the_cap_is_evicted_before_a_new_job_uses_it() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-start", "disk_floor_gb = 0\n", free).await;
        small_budget(&n);
        let owner = n.owner();
        let private = layout.job_dir("x", 1).join("target");
        // (a) Alone over the cap (6 MiB > 4): evicted, the job gets it empty.
        let pc = layout.project_cache("pk1");
        let l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
        n.slots.lock().unwrap().release(&pc, &l, Some("c"));
        put(&pc.join("target-1/old"), 6 * MIB);
        let mut l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
        assert_eq!((l.slot, l.warmth), (Some(1), "warm"));
        let lines = n.fit_leased_slot(&owner, &mut l, "j1", 1, "w1").await;
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].contains("over the node's warm cap") && lines[0].contains("builds cold"), "{lines:?}");
        assert_eq!(l.warmth, "cold");
        assert!(!pc.join("target-1").exists(), "never handed to the job");
        assert!(!std::fs::read_to_string(pc.join("slots.json")).unwrap().contains("\"1\""), "its last sha is forgotten");
        let m = read_slot_meta(&pc, 1).expect("the slot's meta names its job");
        assert_eq!((m.server_slot, m.workspace.as_str(), m.job.as_str(), m.generation, m.bytes), (0, "w1", "j1", 1, 0));
        assert!(n.slot_holds.lock().unwrap().contains_key(&pc.join("target-1")), "held while the job runs");
        wait_until("the evicted tree is deleted", || no_evicted_left(&pc)).await;
        n.slots.lock().unwrap().release(&pc, &l, None);
        assert!(n.unhold_slot(&l.dir).is_some());
        // (b) Under the cap alone (3 MiB), but together over with an idle
        // slot (3 + 3 > 4): the idle one goes, the leased one stays warm.
        let pc2 = layout.project_cache("pk2");
        let pc3 = layout.project_cache("pk3");
        let l = n.slots.lock().unwrap().lease(&pc2, "pk2", 1, "c", private.clone());
        n.slots.lock().unwrap().release(&pc2, &l, Some("c"));
        put(&pc2.join("target-1/x"), 3 * MIB);
        put(&pc3.join("target-1/x"), 3 * MIB);
        let mut l = n.slots.lock().unwrap().lease(&pc2, "pk2", 1, "c", private.clone());
        assert!(n.fit_leased_slot(&owner, &mut l, "j2", 1, "w1").await.is_empty());
        assert_eq!(l.warmth, "warm");
        assert!(pc2.join("target-1/x").exists() && !pc3.join("target-1").exists(), "the idle slot went, not the leased one");
        n.slots.lock().unwrap().release(&pc2, &l, Some("c"));
        n.unhold_slot(&l.dir);
        // (c) Together over and the rest is in use: the leased slot goes.
        let pc4 = layout.project_cache("pk4");
        put(&pc4.join("target-1/x"), 3 * MIB);
        n.slot_use.lock().unwrap().insert(pc4.join("target-1"), SlotUse { bytes: 3 << 20, used_at: 0, capped: false });
        n.slots.lock().unwrap().mark_busy("pk4", 1);
        let mut l = n.slots.lock().unwrap().lease(&pc2, "pk2", 1, "c", private.clone());
        let lines = n.fit_leased_slot(&owner, &mut l, "j3", 1, "w1").await;
        assert!(lines.len() == 1 && lines[0].contains("together hold"), "{lines:?}");
        assert_eq!(l.warmth, "cold");
        assert!(!pc2.join("target-1").exists(), "the leased slot went");
        assert!(pc4.join("target-1/x").exists(), "a slot in use is never touched");
        wait_until("the evicted tree is deleted", || no_evicted_left(&pc2)).await;
        // (d) After a restart (nothing measured yet) the slot's meta gives
        // its size without a walk: 6 MiB recorded, so it goes.
        n.slots.lock().unwrap().release(&pc2, &l, None);
        n.unhold_slot(&l.dir);
        let pc5 = layout.project_cache("pk5");
        put(&pc5.join("target-1/x"), 1024);
        write_slot_meta(&pc5, 1, &SlotMeta { server_slot: 0, workspace: "w0".into(), job: "j0".into(), generation: 1, used_at: 5, bytes: 6 << 20 });
        let mut l = n.slots.lock().unwrap().lease(&pc5, "pk5", 1, "c", private.clone());
        let lines = n.fit_leased_slot(&owner, &mut l, "j4", 1, "w1").await;
        assert!(lines.len() == 1 && lines[0].contains("held 0.0 GiB, over"), "{lines:?}");
        assert!(!pc5.join("target-1").exists(), "the recorded size counts");
        assert_eq!(read_slot_meta(&pc5, 1).map(|m| m.job), Some("j4".to_string()), "the meta names the new job");
    }

    /// Rule 2 end to end (a job with source, on a real warm slot): past the
    /// whole disk budget the job stops (`failed / disk_budget`) and its
    /// slot goes when it ends; between the warm cap and the budget it runs
    /// on and the slot goes at its end; and the next job on that slot,
    /// planted over the cap again, starts on an empty one (rule 1).
    #[tokio::test]
    async fn a_running_jobs_slot_past_the_budget_stops_it_and_past_the_cap_goes_at_its_end() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-busy", "disk_floor_gb = 0\n", free).await;
        small_budget(&n);
        let (repo, _first, second) = crate::sync::tests::repo_with_commits("disk-busy-repo");
        let run = |id: &str, script: &str| {
            let mut a = crate::ledger::tests::assign(id, 1);
            a.plan.src = Some(k2_node_proto::frames::Src { project_key: "pk1".into(), remote_url: Some(repo.display().to_string()), commit: second.clone(), dirty: None, slots: 1, cold_slot: false });
            a.plan.argv = vec!["/bin/sh".into(), "-c".into(), script.into()];
            a.fence.plan_digest = a.plan.digest().unwrap();
            assert_eq!(n.on_assign(&n.owner(), a), Some((id.to_string(), 1)));
        };
        // 0.46.20: the job's warm folder is named by (server, workspace, key).
        let pc = layout.project_cache(&crate::node::warm::folder_key(&"c".repeat(64), "w", "pk1"));
        let slot = pc.join("target-1");
        let blob_is = |b: usize| {
            let p = slot.join("blob");
            move || std::fs::metadata(&p).is_ok_and(|m| m.len() == b as u64)
        };
        // Past the budget (10 MiB > 8): stopped, then evicted.
        run("big", "head -c 10485760 /dev/zero > \"$CARGO_TARGET_DIR/blob\" && sleep 30");
        wait_until("big wrote its blob", blob_is(10 * MIB)).await;
        assert!(read_slot_meta(&pc, 1).is_some_and(|m| m.job == "big" && m.workspace == "w"), "the slot names its job");
        assert_eq!(n.busy_slot_pass().await, vec![(0u8, "big".to_string())]);
        let r = ended(&n, "big").await;
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Failed, Some(DISK_BUDGET)), "{:?}", r.detail);
        assert!(r.detail.as_deref().is_some_and(|d| d.contains("more than the node's whole disk budget of")), "{:?}", r.detail);
        wait_until("big's slot is evicted", || !slot.exists() && read_slot_meta(&pc, 1).is_none() && no_evicted_left(&pc)).await;
        assert!(n.slot_holds.lock().unwrap().is_empty(), "no hold left");
        // Between the cap and the budget (6 MiB): runs on, evicted at its end.
        run("mid", "head -c 6291456 /dev/zero > \"$CARGO_TARGET_DIR/blob\" && sleep 2");
        wait_until("mid wrote its blob", blob_is(6 * MIB)).await;
        assert!(n.busy_slot_pass().await.is_empty(), "under the budget: never stopped");
        assert!(n.slot_holds.lock().unwrap().get(&slot).is_some_and(|h| h.over_cap && h.stopped.is_none()));
        let r = ended(&n, "mid").await;
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Done, None), "{:?}", r.detail);
        wait_until("mid's slot is evicted at its end", || !slot.exists() && no_evicted_left(&pc)).await;
        // Rule 1 end to end: a slot over the cap is emptied before a job.
        put(&slot.join("old"), 6 * MIB);
        run("next", "test ! -e \"$CARGO_TARGET_DIR/old\"");
        let r = ended(&n, "next").await;
        assert_eq!(r.state, JobState::Done, "the job found its slot empty: {:?}", r.exit);
        assert_eq!(r.src.as_ref().and_then(|s| s.warmth.as_deref()), Some("cold"));
        let log = std::fs::read(layout.job_dir("next", 1).join("log")).unwrap();
        let said = b"evicted before this job";
        assert!(log.windows(said.len()).any(|w| w == said), "the job's log says why it builds cold");
        assert!(slot.exists() && !slot.join("old").exists(), "under the cap after it: it stays warm");
    }

    #[test]
    fn near_the_budget_is_85_to_100_percent() {
        assert!(!near_budget(84, 100) && near_budget(85, 100) && near_budget(100, 100) && !near_budget(101, 100));
        assert!(!near_budget(0, 0), "no budget, no warning");
        assert!(near_budget(255 * GIB, 300 * GIB) && !near_budget(254 * GIB, 300 * GIB));
        let d = near_budget_detail(270 * GIB, 300 * GIB);
        assert!(d.starts_with("disk warning: ") && d.contains("270 GiB, 90%") && d.contains("budget of 300 GiB"), "{d}");
    }

    /// The disk warning: a running job's slot at 85% of the budget or more
    /// gets one line in its own log and runs on; under 85% it gets none.
    #[tokio::test]
    async fn a_slot_near_the_budget_warns_its_job_once_and_it_runs_on() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-near", "disk_floor_gb = 0\n", free).await;
        small_budget(&n);
        let (repo, _first, second) = crate::sync::tests::repo_with_commits("disk-near-repo");
        let run = |id: &str, script: &str| {
            let mut a = crate::ledger::tests::assign(id, 1);
            a.plan.src = Some(k2_node_proto::frames::Src { project_key: "pk1".into(), remote_url: Some(repo.display().to_string()), commit: second.clone(), dirty: None, slots: 1, cold_slot: false });
            a.plan.argv = vec!["/bin/sh".into(), "-c".into(), script.into()];
            a.fence.plan_digest = a.plan.digest().unwrap();
            assert_eq!(n.on_assign(&n.owner(), a), Some((id.to_string(), 1)));
        };
        // 0.46.20: the job's warm folder is named by (server, workspace, key).
        let pc = layout.project_cache(&crate::node::warm::folder_key(&"c".repeat(64), "w", "pk1"));
        let slot = pc.join("target-1");
        let blob_is = |b: usize| {
            let p = slot.join("blob");
            move || std::fs::metadata(&p).is_ok_and(|m| m.len() == b as u64)
        };
        let log_has = |id: &str, what: &'static str| {
            let p = layout.job_dir(id, 1).join("log");
            move || std::fs::read(&p).is_ok_and(|l| l.windows(what.len()).any(|w| w == what.as_bytes()))
        };
        // 7 MiB of an 8 MiB budget (87%): warned, never stopped.
        run("near", "head -c 7340032 /dev/zero > \"$CARGO_TARGET_DIR/blob\" && sleep 8");
        wait_until("near wrote its blob", blob_is(7 * MIB)).await;
        assert!(n.busy_slot_pass().await.is_empty(), "under the budget: runs on");
        wait_until("near's log has the warning", log_has("near", "[k2-node] disk warning: this job's warm target slot is")).await;
        // Said once: a second walk doesn't arm it again.
        assert!(n.busy_slot_pass().await.is_empty());
        assert!(n.slot_holds.lock().unwrap().get(&slot).is_some_and(|h| h.near_said && h.near.is_none()));
        let r = ended(&n, "near").await;
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Done, None), "{:?}", r.detail);
        let log = std::fs::read(layout.job_dir("near", 1).join("log")).unwrap();
        let said = b"disk warning";
        assert_eq!(log.windows(said.len()).filter(|w| w == said).count(), 1, "one warning");
        wait_until("near's slot is evicted (over the cap)", || !slot.exists() && no_evicted_left(&pc)).await;
        // 5 MiB (62%): no warning.
        run("low", "head -c 5242880 /dev/zero > \"$CARGO_TARGET_DIR/blob\" && sleep 3");
        wait_until("low wrote its blob", blob_is(5 * MIB)).await;
        assert!(n.busy_slot_pass().await.is_empty());
        assert!(n.slot_holds.lock().unwrap().get(&slot).is_some_and(|h| !h.near_said));
        let r = ended(&n, "low").await;
        assert_eq!(r.state, JobState::Done);
        assert!(!log_has("low", "disk warning")(), "no warning under 85%");
    }

    /// Rule 2 touches only the job whose own slot is past the budget:
    /// another server's job and slot, a held slot between the cap and the
    /// budget, and idle slots are never touched; the pass deletes nothing.
    #[tokio::test]
    async fn the_busy_slot_pass_stops_only_the_job_whose_slot_is_past_the_budget() {
        use k2_node_proto::share::{Network, ServersFile, ShareLimits, Trust};
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-busy-share", "disk_floor_gb = 0\n", free).await;
        small_budget(&n);
        let mut f = ServersFile::new(&"a".repeat(64), "o", ShareLimits::owner(2, 8, 16, 100, Network::On), 8, 1, "local:t");
        for slot in [1u8, 2] {
            let mut e = f.servers[0].clone();
            e.slot = slot;
            e.label = format!("s{slot}");
            e.fp_prefix = format!("{:016x}", slot);
            e.trust = Trust::Own;
            e.set_limits(&ShareLimits::new_server(Trust::Own, false));
            e.disk_gb = 100;
            f.servers.push(e);
        }
        std::fs::write(layout.config.join(k2_node_proto::share::SERVERS_FILE), toml::to_string(&f).unwrap()).unwrap();
        let mut tens = Vec::new();
        for slot in [1u8, 2] {
            layout.tenant(slot).ensure_state().unwrap();
            crate::identity::write_pin(&layout.tenant(slot).pin(), &crate::identity::Pin::for_test("n")).unwrap();
            tens.push(n.add_tenant(slot).await.unwrap());
        }
        let mut sessions = Vec::new();
        for s in [0u8, 1, 2] {
            let limits = ShareLimits { max_running: 2, ..ShareLimits::new_server(Trust::Own, false) };
            n.fairq.set_share(s, Some(crate::fairq::ShareInfo { label: format!("s{s}"), limits, status: k2_node_proto::share::ServerStatus::Active }));
            n.fairq.set_protocol(s, Some(3));
        }
        for t in &tens {
            let (tx, rx) = tokio::sync::mpsc::channel(256);
            t.hub.attach(tx);
            sessions.push(rx);
        }
        let start = |t: &Arc<Tenant>, id: &str| {
            let mut a = crate::ledger::tests::assign(id, 1);
            a.plan.argv = vec!["/bin/sleep".into(), "30".into()];
            a.fence.plan_digest = a.plan.digest().unwrap();
            assert_eq!(n.on_assign(t, a), Some((id.to_string(), 1)));
            n.fairq.tick(&n);
        };
        start(&tens[0], "one");
        start(&tens[1], "two");
        let t0 = std::time::Instant::now();
        while n.running_ids().len() < 2 {
            n.fairq.tick(&n);
            assert!(t0.elapsed() < Duration::from_secs(20), "both never ran: {:?}", n.running_by_tenant());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        // Server 1's job holds 10 MiB (past the 8 MiB budget); server 2's
        // 6 MiB (over the 4 MiB cap, under the budget); server 2 also has
        // an idle slot of 10 MiB nobody holds.
        let s1 = layout.tenant(1).cache().join("pk/target-1");
        let s2 = layout.tenant(2).cache().join("pk/target-1");
        let idle = layout.tenant(2).cache().join("pk9/target-1");
        for (d, mib) in [(&s1, 10), (&s2, 6), (&idle, 10)] {
            put(&d.join("blob"), mib * MIB);
        }
        n.rehold_slot(s1.clone(), 1, "one", 1);
        n.rehold_slot(s2.clone(), 2, "two", 1);
        assert_eq!(n.busy_slot_pass().await, vec![(1u8, "one".to_string())]);
        wait_until("one ends", || tens[0].ledger.lock().unwrap().get("one", 1).unwrap().unwrap().state.is_terminal()).await;
        let r = tens[0].ledger.lock().unwrap().get("one", 1).unwrap().unwrap();
        assert_eq!((r.state, r.reason.as_deref()), (JobState::Failed, Some(DISK_BUDGET)));
        assert!(r.detail.as_deref().is_some_and(|d| d.contains("warm target slot reached")), "{:?}", r.detail);
        assert_eq!(n.running_ids(), vec!["two".to_string()], "another server's job runs on");
        for d in [&s1, &s2, &idle] {
            assert!(d.join("blob").exists(), "the pass deletes nothing: {}", d.display());
        }
        assert!(n.slot_holds.lock().unwrap().get(&s2).is_some_and(|h| h.over_cap && h.stopped.is_none()), "between: marked for its end, not stopped");
        // Walked just now: nothing is due again, nothing more stops.
        assert!(n.busy_slot_pass().await.is_empty());
        n.stop_all(JobState::Cancelled, "test_over");
    }

    #[test]
    fn headroom_is_room_for_the_most_recent_growth_under_90_percent() {
        assert_eq!(expected_growth(&[], 150 * GIB), 150 * GIB / 4, "at least a quarter of the budget");
        assert_eq!(expected_growth(&[10 * GIB, 80 * GIB, 5 * GIB], 150 * GIB), 80 * GIB);
        assert!(past_headroom(56 * GIB, 80 * GIB, 150 * GIB) && !past_headroom(55 * GIB, 80 * GIB, 150 * GIB), "135 GiB is 90% of 150");
        assert!(!past_headroom(1, 0, 0), "no budget, no rule");
        assert_eq!(
            headroom_detail(1, 120 * GIB, &[80 * GIB, 10 * GIB], 150 * GIB),
            "warm slot 1 cleaned before this job: 120 GiB → 0, a cold build (its recent jobs grew it by up to 80 GiB, and that would pass 90% of the node's disk budget of 150 GiB)"
        );
    }

    /// The headroom rule: a slot under the cap whose size plus the most
    /// its recent jobs grew it would pass 90% of the budget is cleaned
    /// before the next job (with a line), and keeps its growth list; a
    /// slot with room stays warm.
    #[tokio::test]
    async fn a_slot_without_headroom_for_its_growth_is_cleaned_and_one_with_room_stays() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-headroom", "disk_floor_gb = 0\n", free).await;
        // 8 MiB: the cap is 4 MiB, 90% is 7.2 MiB.
        small_budget(&n);
        let owner = n.owner();
        let private = layout.job_dir("x", 1).join("target");
        let warm = |pc: &Path, key: &str, size: u64, growth: Vec<u64>| {
            std::fs::create_dir_all(pc).unwrap();
            let l = n.slots.lock().unwrap().lease(pc, key, 1, "c", private.clone());
            n.slots.lock().unwrap().release(pc, &l, Some("c"));
            put(&pc.join("target-1/x"), 1024);
            write_slot_meta(pc, 1, &SlotMeta { server_slot: 0, workspace: "w0".into(), job: "j0".into(), generation: 1, used_at: 5, bytes: size });
            std::fs::write(slot_growth_path(pc, 1), serde_json::to_vec(&growth).unwrap()).unwrap();
            let l = n.slots.lock().unwrap().lease(pc, key, 1, "c", private.clone());
            assert_eq!((l.slot, l.warmth), (Some(1), "warm"));
            l
        };
        // (a) 3 MiB, and its jobs grew it by up to 5 MiB: 8 > 7.2.
        let pc = layout.project_cache("pk1");
        let mut l = warm(&pc, "pk1", 3 << 20, vec![1 << 20, 5 << 20, 2 << 20]);
        let lines = n.fit_leased_slot(&owner, &mut l, "j1", 1, "w1").await;
        assert!(lines.len() == 1 && lines[0].starts_with("warm slot 1 cleaned before this job: ") && lines[0].contains("a cold build (its recent jobs grew it by up to") && lines[0].contains("would pass 90% of the node's disk budget of"), "{lines:?}");
        assert_eq!(l.warmth, "cold");
        assert!(!pc.join("target-1").exists(), "never handed to the job");
        let m = read_slot_meta(&pc, 1).expect("the slot's meta names its job");
        assert_eq!((m.job.as_str(), m.bytes), ("j1", 0));
        assert_eq!(read_slot_growth(&pc, 1), vec![1 << 20, 5 << 20, 2 << 20], "the growth list outlives the eviction");
        assert_eq!(n.slot_holds.lock().unwrap().get(&l.dir).map(|h| h.start_bytes), Some(0));
        wait_until("the evicted tree is deleted", || no_evicted_left(&pc)).await;
        n.slots.lock().unwrap().release(&pc, &l, None);
        n.unhold_slot(&l.dir);
        // (b) 3 MiB, grown by up to 3 MiB: 6 < 7.2, it stays warm.
        let pc2 = layout.project_cache("pk2");
        let mut l = warm(&pc2, "pk2", 3 << 20, vec![3 << 20, 1 << 20]);
        assert!(n.fit_leased_slot(&owner, &mut l, "j2", 1, "w1").await.is_empty());
        assert_eq!(l.warmth, "warm");
        assert!(pc2.join("target-1/x").exists());
        let m = read_slot_meta(&pc2, 1).unwrap();
        assert_eq!((m.job.as_str(), m.bytes, read_slot_growth(&pc2, 1)), ("j2", 3 << 20, vec![3 << 20, 1 << 20]));
        assert_eq!(n.slot_holds.lock().unwrap().get(&l.dir).map(|h| h.start_bytes), Some(3 << 20), "the size it started with");
    }

    /// When a job ends, its slot's meta records how much it grew the
    /// slot: its size at the end, or the most a walk saw while it ran,
    /// less its size at the start. The last 4 are kept.
    #[tokio::test]
    async fn a_jobs_growth_of_its_slot_is_recorded_and_the_last_4_kept() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-growth", "disk_floor_gb = 0\n", free).await;
        small_budget(&n);
        let owner = n.owner();
        let private = layout.job_dir("x", 1).join("target");
        let pc = layout.project_cache("pk1");
        let dir = pc.join("target-1");
        std::fs::create_dir_all(&pc).unwrap();
        const KIB: u64 = 1 << 10;
        for i in 1..=5u64 {
            let mut l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
            assert!(n.fit_leased_slot(&owner, &mut l, &format!("j{i}"), 1, "w1").await.is_empty());
            let start = n.slot_holds.lock().unwrap().get(&dir).unwrap().start_bytes;
            assert_eq!(start, read_slot_meta(&pc, 1).unwrap().bytes, "the size at its start");
            put(&dir.join(format!("f{i}")), (i * 64 * KIB) as usize);
            if i == 5 {
                // A walk while it ran saw 1 MiB more than it ends with.
                n.slot_holds.lock().unwrap().get_mut(&dir).unwrap().peak_bytes = start + (1 << 20);
            }
            n.slots.lock().unwrap().release(&pc, &l, Some("c"));
            let held = n.unhold_slot(&dir);
            n.after_slot_use(&dir, held).await;
        }
        let g = read_slot_growth(&pc, 1);
        assert_eq!(g.len(), GROWTH_KEPT, "{g:?}");
        // Jobs 2 to 4 wrote 128, 192 and 256 KiB (job 1's 64 is gone).
        for (k, kib) in [(0, 128), (1, 192), (2, 256)] {
            assert!(g[k] >= kib * KIB && g[k] < (kib + 64) * KIB, "{g:?}");
        }
        assert_eq!(g[3], 1 << 20, "the walk's peak counts: {g:?}");
        assert!(dir.join("f5").exists(), "under the cap and with room: it stays");
    }

    /// A slot from before growth was recorded has no growth file: no
    /// history, and its meta reads as before. An unreadable file is no
    /// history either, and a list longer than 4 is cut on the next add.
    #[test]
    fn a_slot_without_a_readable_growth_file_has_no_history() {
        let d = crate::util::temp_dir("meta-old");
        std::fs::write(slot_meta_path(&d, 1), br#"{"server_slot":0,"workspace":"w","job":"j","generation":2,"used_at":7,"bytes":1024}"#).unwrap();
        let m = read_slot_meta(&d, 1).expect("an old meta reads");
        assert_eq!((m.job.as_str(), m.generation, m.bytes), ("j", 2, 1024));
        assert!(read_slot_growth(&d, 1).is_empty());
        std::fs::write(slot_growth_path(&d, 1), b"not json").unwrap();
        assert!(read_slot_growth(&d, 1).is_empty());
        std::fs::write(slot_growth_path(&d, 1), b"[1,2,3,4,5,6]").unwrap();
        record_growth(&d, 1, 7);
        assert_eq!(read_slot_growth(&d, 1), vec![4, 5, 6, 7]);
    }

    /// A slot too big to measure (its walk stopped at the entry cap: 10
    /// here, 2 million on a node) counts as over the cap: cleaned before
    /// a job; and one that got that big while a job ran goes at its end
    /// (never stopped for it: its counted bytes are under the budget).
    #[tokio::test]
    async fn a_slot_too_big_to_measure_is_cleaned_at_start_and_at_its_jobs_end() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node_with("disk-capped", "disk_floor_gb = 0\n", free, |o| o.slot_walk_max = 10).await;
        let owner = n.owner();
        let private = layout.job_dir("x", 1).join("target");
        let pc = layout.project_cache("pk1");
        let slot = pc.join("target-1");
        std::fs::create_dir_all(&pc).unwrap();
        let l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
        n.slots.lock().unwrap().release(&pc, &l, Some("c"));
        for i in 0..20 {
            put(&slot.join(format!("f{i}")), 1024);
        }
        let mut l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
        assert_eq!((l.slot, l.warmth), (Some(1), "warm"));
        let lines = n.fit_leased_slot(&owner, &mut l, "j1", 1, "w1").await;
        assert_eq!(lines, vec!["warm slot 1 was too big to measure (over 2 million files): cleaned before this job, a cold build".to_string()]);
        assert_eq!(l.warmth, "cold");
        assert!(!slot.exists(), "never handed to the job");
        wait_until("the evicted tree is deleted", || no_evicted_left(&pc)).await;
        // The job fills it past the walk's cap.
        for i in 0..20 {
            put(&slot.join(format!("g{i}")), 1024);
        }
        assert!(n.busy_slot_pass().await.is_empty(), "not stopped");
        assert!(n.slot_holds.lock().unwrap().get(&slot).is_some_and(|h| h.over_cap && h.stopped.is_none()), "over the cap");
        n.slots.lock().unwrap().release(&pc, &l, Some("c"));
        let held = n.unhold_slot(&slot);
        n.after_slot_use(&slot, held).await;
        assert!(!slot.exists(), "evicted at its end");
    }

    /// The case the headroom rule is for: a job grows its slot past the
    /// cap, so the slot is evicted when it ends. Its growth is kept, and
    /// once the slot is warm again the next job finds no room for it.
    #[tokio::test]
    async fn a_slot_evicted_for_its_size_at_job_end_keeps_its_growth_for_the_headroom_rule() {
        let free = Arc::new(AtomicU64::new(500 * GIB));
        let (n, layout) = node("disk-end-growth", "disk_floor_gb = 0\n", free).await;
        // 8 MiB: the cap is 4 MiB, 90% is 7.2 MiB.
        small_budget(&n);
        let owner = n.owner();
        let private = layout.job_dir("x", 1).join("target");
        let pc = layout.project_cache("pk1");
        let dir = pc.join("target-1");
        std::fs::create_dir_all(&pc).unwrap();
        for (i, mib) in [(1, 6), (2, 3), (3, 0)] {
            let mut l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", private.clone());
            let lines = n.fit_leased_slot(&owner, &mut l, &format!("j{i}"), 1, "w1").await;
            if i == 3 {
                // 3 MiB, plus the 6 MiB job 1 grew it by, passes 7.2.
                assert!(lines.len() == 1 && lines[0].starts_with("warm slot 1 cleaned before this job: ") && lines[0].contains("its recent jobs grew it by up to"), "{lines:?}");
                assert!(l.warmth == "cold" && !dir.join("f2").exists(), "job 3 gets it empty");
            } else {
                assert!(lines.is_empty(), "{lines:?}");
                put(&dir.join(format!("f{i}")), mib * MIB);
            }
            n.slots.lock().unwrap().release(&pc, &l, Some("c"));
            let held = n.unhold_slot(&dir);
            n.after_slot_use(&dir, held).await;
            if i == 1 {
                // 6 MiB > the 4 MiB cap: evicted when it ended, meta and all…
                assert!(!dir.exists() && read_slot_meta(&pc, 1).is_none(), "evicted at its end");
                // …but not how much it grew the slot.
                let g = read_slot_growth(&pc, 1);
                assert!(g.len() == 1 && g[0] >= 6 << 20, "{g:?}");
            }
            if i == 2 {
                assert!(dir.join("f2").exists(), "3 MiB: it stays warm");
                assert_eq!(read_slot_growth(&pc, 1).len(), 2);
            }
        }
    }

    /// A growth file whose slot is gone is never a slot: not idle, not
    /// measured, not evicted by the trim, the gc or the disk-low pass; it
    /// stays, and a lease of that slot number starts cold with nothing
    /// to clean.
    #[tokio::test]
    async fn a_growth_file_alone_never_counts_as_a_slot() {
        let free = Arc::new(AtomicU64::new(55 * GIB));
        let (n, layout) = node("disk-growth-alone", "disk_floor_gb = 50\n", free).await;
        small_budget(&n);
        let pc = layout.project_cache("pk1");
        std::fs::create_dir_all(&pc).unwrap();
        record_growth(&pc, 1, 6 << 20);
        assert!(n.idle_slots().is_empty(), "not idle");
        assert!(n.trim_warm_slots().await.is_empty());
        assert!(n.gc_slots(n.now() + 1).is_empty());
        assert!(n.disk_guard_pass().await.is_empty(), "inside the margin: reclaims, nothing to stop");
        assert_eq!(n.slot_size(&pc.join("target-1")).await.bytes, 0);
        assert!(n.slot_use.lock().unwrap().is_empty(), "never measured");
        assert!(n.slots.lock().unwrap().list(pc.parent().unwrap()).is_empty(), "never offered as a slot");
        assert_eq!(read_slot_growth(&pc, 1), vec![6 << 20], "it stays");
        let mut l = n.slots.lock().unwrap().lease(&pc, "pk1", 1, "c", layout.job_dir("x", 1).join("target"));
        assert_eq!(l.warmth, "cold");
        assert!(n.fit_leased_slot(&n.owner(), &mut l, "j1", 1, "w1").await.is_empty(), "nothing to clean");
        assert!(!pc.join("target-1").exists());
    }
}
