//! The per-node fair queue (§10.2, lifted from FICC's fair scheduler).
//! Pure: the daemon feeds it the queue, what's running and the node's
//! last offer, and it answers which job to place next (one placement per
//! call) plus, for display, each queued job's position and reason. Solo
//! nodes only: a shared node keeps its own queue (`k2_node_proto::queue`).
//!
//! Order (the airport: prd-compute-job-tiers-v2 + Rosson 10-28;
//! [`super::proto::tiers`]):
//! - **CI** first, strictly by `created_at`;
//! - then **Priority** and **Standard** alternate (the one that didn't get
//!   the last placement first, [`Turns::last_line`]), so Standard never
//!   starves;
//! - then **Batch**, only on an idle node (nothing running, nothing else
//!   placed), one at a time;
//! - inside each line but CI: jobs waiting an hour or more first by
//!   `created_at` (they skip the turns, never the line); then round-robin
//!   across workspaces (after the last placed), then across submitters in
//!   each workspace (after the last placed there), strict FIFO by
//!   `created_at` per (workspace, submitter) for Standard and Batch;
//! - limits: the node's `parallel_max` and room, each grant's
//!   `max_parallel`, and the grant's per-submitter cap when set (L3; CI
//!   never counts);
//! - **next free slot**: a CI or Priority job that waits only for room on
//!   the node (`parallel_full`, `local_resource_limit`, `waiting_for_idle`,
//!   `exclusive_running`) holds every start ordered after it. Any other
//!   refusal (the grant's cap, a missing tool, a per-job disk ask) never
//!   holds (T3). A Standard head never holds, except an exclusive job at
//!   the head of the order waiting for an idle node, so a stream of small
//!   jobs can't starve it. Batch never holds.
//!
//! - **expected run time** (design-compute-duration-aware-queue-v1): inside
//!   each rotation round of Priority, Standard and Batch (one job per
//!   workspace, one per submitter there), the job expected to end sooner
//!   goes first: key = its estimate ([`QueuedJob::est_secs`]; none counts
//!   as [`AVG_EST_SECS`]) less the time it has waited, so a long job rises
//!   as it waits. A round with no estimate at all keeps today's order, and
//!   CI stays strict arrival. An hour-old Standard job waiting for room
//!   that this server's running jobs hold takes the next free slot (its
//!   wait is bounded). **Backfill**: a newer job may start ahead of a job
//!   that waits for room only when its own estimate is known and, with a
//!   quarter more, it ends before the soonest expected end of a running
//!   job ([`Load::shadow`]): the waiting job can't start before then, so
//!   the newer one never delays it. Under an hour-old hold whose running
//!   jobs' ends aren't all known, [`AGED_IDLE_BOUND_SECS`] stands in, so
//!   the hold never leaves a node idle long.
//!
//! Tiers never stop a running job (R3): this only ever places queued ones.

use std::collections::{BTreeMap, HashMap, VecDeque};

use super::proto::frames::{Offer, Refusal};
use super::proto::refusal::{self, JobAsk};
use super::proto::tiers::{self, Line, Tier};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedJob {
    pub id: String,
    pub workspace_id: String,
    pub created_at: i64,
    pub exclusive: bool,
    pub cpu_millis: Option<u64>,
    pub mem_bytes: Option<u64>,
    pub disk_bytes: u64,
    pub needs_git: bool,
    /// The job's tier as the server stored it (CI only with `allow_ci`,
    /// checked at submit).
    pub tier: Tier,
    /// Who sent it (`compute_jobs.submitter`): the turns inside a
    /// workspace and the per-submitter cap. `None` = an old row.
    pub submitter: Option<String>,
    /// GPU jobs (0.46.11): GPUs it needs (`Plan.gpu`; 0 = none).
    pub gpus: u32,
    /// Its expected run time in seconds (earlier runs of its family, else
    /// the `--expect` it was sent with; `compute_jobs.est_secs`). `None`:
    /// unknown, ordered as [`AVG_EST_SECS`] and never backfilled.
    pub est_secs: Option<u64>,
    /// Auto-placed (no node named): K2 may start it on another node, so
    /// its submitter's younger auto jobs never wait behind it here while it
    /// only waits for room ([`Opts::auto_passes_room_wait`]).
    pub auto: bool,
}

/// What a job with no estimate counts as when jobs are ordered by expected
/// run time (the node queue's `default_est_secs`).
pub const AVG_EST_SECS: u64 = 600;

/// An hour-old job holding the next free slot while the ends of the jobs
/// running aren't all known: jobs that end (with a quarter more) within
/// this long may still start meanwhile, so the hold never idles a node
/// for long.
pub const AGED_IDLE_BOUND_SECS: u64 = 600;

/// A job started ahead of a waiting one (backfill).
pub const BACKFILLED: &str = "backfilled";

/// The newer rules on or off ([`Opts::today`] = 0.46.17's, the
/// simulations' "before").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opts {
    /// Order by expected run time, backfill and the hour-old hold.
    pub by_duration: bool,
    /// An auto job is never held behind its submitter's older auto job
    /// that waits for room here (that one may start on another node; the
    /// younger one fits now). Pinned jobs keep strict FIFO.
    pub auto_passes_room_wait: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self { by_duration: true, auto_passes_room_wait: true }
    }
}

impl Opts {
    /// The rules as they were in 0.46.17.
    pub fn today() -> Self {
        Self { by_duration: false, auto_passes_room_wait: false }
    }
}

/// Ordering key: expected seconds less seconds waited (never below 0).
pub fn duration_key(est_secs: Option<u64>, waited_secs: i64) -> u64 {
    est_secs.unwrap_or(AVG_EST_SECS).saturating_sub(waited_secs.max(0) as u64)
}

/// The central hold's offer order (the sweeper, design-compute-duration-
/// aware-queue-v1): tier (CI, Priority, Standard, Batch); then, in a tier
/// where some job has an estimate (`tier_timed`) and never in CI,
/// hour-old jobs first by arrival and the rest by [`duration_key`]. Sort
/// a list that is oldest first, stably, by this key: a tier with no
/// estimate keeps oldest first, as before.
pub fn dispatch_key(tier: Tier, created_at: i64, est_secs: Option<u64>, now: i64, tier_timed: bool) -> (u8, u8, u64) {
    let rank = dispatch_rank(tier);
    let waited = now - created_at;
    if !tier_timed || tier.line() == Line::Ci || tiers::aged(waited, tiers::AGE_SECS) {
        return (rank, 0, 0);
    }
    (rank, 1, duration_key(est_secs, waited))
}

/// Tier rank for [`dispatch_key`]: CI, Priority, Standard, Batch.
pub fn dispatch_rank(t: Tier) -> u8 {
    match t.line() {
        Line::Ci => 0,
        Line::Priority => 1,
        Line::Batch => 3,
        _ => 2,
    }
}

/// Does a job expected to run `est` seconds end, with a quarter more,
/// within `bound` seconds? Unknown either way: no.
pub fn ends_within(est: Option<u64>, bound: Option<u64>) -> bool {
    matches!((est, bound), (Some(e), Some(b)) if e.saturating_add(e / 4) <= b)
}

impl QueuedJob {
    fn sub(&self) -> &str {
        self.submitter.as_deref().unwrap_or("")
    }
}

/// What is on the node right now (from the controller registry).
#[derive(Debug, Clone, Default)]
pub struct Load {
    pub running_by_workspace: HashMap<String, u32>,
    pub exclusive_running: bool,
    /// Running non-CI jobs per (workspace, submitter) (L3).
    pub running_by_submitter: HashMap<(String, String), u32>,
    /// Each running job's expected seconds left (`None`: unknown). The
    /// backfill shadow is their soonest end, known only when every one is.
    pub running_left: Vec<Option<u64>>,
}

/// Who got the last placements on a node (the engine keeps one per node).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turns {
    pub last_ws: Option<String>,
    /// Per workspace: the submitter placed last there.
    pub last_submitter: HashMap<String, String>,
    /// Priority or Standard: which got the last placement.
    pub last_line: Option<Line>,
}

impl Turns {
    /// Only the workspace rotation (0.46.5's state).
    pub fn ws(last: Option<&str>) -> Self {
        Self { last_ws: last.map(str::to_string), ..Default::default() }
    }

    /// `j` was placed.
    pub fn served(&mut self, j: &QueuedJob) {
        self.note(&j.workspace_id, j.submitter.as_deref(), j.tier);
    }

    /// A job of `workspace_id`, `submitter`, `tier` was placed (or sent).
    pub fn note(&mut self, workspace_id: &str, submitter: Option<&str>, tier: Tier) {
        self.last_ws = Some(workspace_id.to_string());
        self.last_submitter.insert(workspace_id.to_string(), submitter.unwrap_or("").to_string());
        let line = tier.line();
        if matches!(line, Line::Priority | Line::Standard) {
            self.last_line = Some(line);
        }
    }
}

impl Load {
    pub fn total(&self) -> u32 {
        self.running_by_workspace.values().sum()
    }

    /// The soonest expected end of a running job, in seconds from now,
    /// when every running job's end is known (none running: `None`).
    pub fn shadow(&self) -> Option<u64> {
        if self.running_left.is_empty() || self.running_left.len() as u32 != self.total() {
            return None;
        }
        self.running_left.iter().copied().collect::<Option<Vec<u64>>>()?.into_iter().min()
    }
}

/// The scheduler's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The job to assign now, if any.
    pub place: Option<String>,
    /// Every queued job's 1-based position and why it waits.
    pub waiting: BTreeMap<String, (usize, Refusal)>,
    /// `place` starts ahead of an older job that waits for room
    /// (backfill): why it may ([`BACKFILLED`]).
    pub backfill: Option<Refusal>,
}

/// Grant cap reached for a workspace.
pub const GRANT_PARALLEL_FULL: &str = "grant_parallel_full";
/// The controller owner paused or is draining the node.
pub const CONTROLLER_PAUSED: &str = "controller_paused";

/// The job asks for more CPU or memory than the node's caps (its policy
/// totals), so it can never start there. Never queued: refused at submit,
/// failed if already queued, and never blocks the jobs behind it.
pub const EXCEEDS_NODE_CAPS: &str = "exceeds_node_caps";

/// `Some` when `job` can never start on the node behind `offer`, whatever
/// else is running: its `--cpus` / `--mem` exceed the node's caps. A cap of
/// 0 means the node didn't say, and never refuses.
pub fn never_fits(offer: &Offer, job: &QueuedJob) -> Option<Refusal> {
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    if let Some(m) = job.mem_bytes.filter(|m| offer.caps.mem_bytes > 0 && *m > offer.caps.mem_bytes) {
        return Some(Refusal::new(
            EXCEEDS_NODE_CAPS,
            format!("the job asks for {:.1} GB of memory; the node allows at most {:.1} GB", gb(m), gb(offer.caps.mem_bytes)),
        ));
    }
    if let Some(c) = job.cpu_millis.filter(|c| offer.caps.cpu_millis > 0 && *c > offer.caps.cpu_millis) {
        return Some(Refusal::new(
            EXCEEDS_NODE_CAPS,
            format!("the job asks for {:.2} CPUs; the node allows at most {:.2}", c as f64 / 1000.0, offer.caps.cpu_millis as f64 / 1000.0),
        ));
    }
    // GPU jobs (0.46.11): a node with no GPU for this server never starts
    // a GPU job (its owner turned GPU jobs off, or never on for it).
    if job.gpus > offer.caps.gpus {
        return Some(Refusal::new(
            crate::compute::proto::gpu::codes::GPU_UNAVAILABLE,
            "the job asks for a GPU; this node runs no GPU jobs for this server (its owner turns them on at the machine: sudo k2-node admin gpu on)",
        ));
    }
    None
}

/// A `local_resource_limit` refusal with the numbers in its message
/// (display only; the code is unchanged): what the job asks for, what is
/// free under the node's caps, and how many jobs run. Other refusals pass
/// through as they are.
pub fn with_numbers(r: Refusal, offer: &Offer, job: &QueuedJob, running: u32) -> Refusal {
    if r.code != refusal::LOCAL_RESOURCE_LIMIT {
        return r;
    }
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    let cpus = |m: u64| m as f64 / 1000.0;
    let mut asks = Vec::new();
    if let Some(m) = job.mem_bytes {
        asks.push(format!("{:.1} GB", gb(m)));
    }
    if let Some(c) = job.cpu_millis {
        asks.push(format!("{} CPUs", fmt_num(cpus(c))));
    }
    Refusal::new(
        refusal::LOCAL_RESOURCE_LIMIT,
        format!(
            "asks {}; {:.1} GB of {:.0} GB and {} of {} CPUs free; {running} running",
            asks.join(" and "),
            gb(offer.free.mem_bytes),
            gb(offer.caps.mem_bytes),
            fmt_num(cpus(offer.free.cpu_millis)),
            fmt_num(cpus(offer.caps.cpu_millis)),
        ),
    )
}

/// 3 → "3", 2.5 → "2.5" (one decimal at most).
fn fmt_num(x: f64) -> String {
    let s = format!("{x:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

fn ask(j: &QueuedJob) -> JobAsk<'_> {
    JobAsk {
        workspace_id: &j.workspace_id,
        cpu_millis: j.cpu_millis,
        mem_bytes: j.mem_bytes,
        disk_bytes: j.disk_bytes,
        exclusive: j.exclusive,
        needs_git: j.needs_git,
        gpus: j.gpus,
    }
}

/// Has `j` waited long enough to skip its line's turns (server clock)?
pub fn aged(j: &QueuedJob, now: i64) -> bool {
    tiers::aged(now - j.created_at, tiers::AGE_SECS)
}

fn fifo(a: &&QueuedJob, b: &&QueuedJob) -> std::cmp::Ordering {
    a.created_at.cmp(&b.created_at).then_with(|| a.id.cmp(&b.id))
}

/// `keys` (sorted, unique) rotated to start just after `last`.
fn rotated<'a>(mut keys: Vec<&'a str>, last: Option<&str>) -> Vec<&'a str> {
    keys.sort_unstable();
    keys.dedup();
    if let Some(last) = last {
        let start = keys.iter().position(|k| *k > last).unwrap_or(0);
        keys.rotate_left(start);
    }
    keys
}

/// Round-robin over `groups` in `keys` order until all are empty, one
/// round (one job per group) at a time.
fn rounds<'a, 'k>(keys: &[&'k str], mut groups: HashMap<&'k str, VecDeque<&'a QueuedJob>>) -> Vec<Vec<&'a QueuedJob>> {
    let mut out = Vec::new();
    loop {
        let round: Vec<&QueuedJob> = keys.iter().filter_map(|k| groups.get_mut(k).and_then(VecDeque::pop_front)).collect();
        if round.is_empty() {
            return out;
        }
        out.push(round);
    }
}

/// The rounds in order, each by [`duration_key`] when any job in it has
/// an estimate (`by_duration`). Ties, and a round with no estimate, keep
/// the rotation order (a stable sort): with no history, today's order.
fn flatten<'a>(now: i64, rounds: Vec<Vec<&'a QueuedJob>>, by_duration: bool) -> Vec<&'a QueuedJob> {
    let mut out = Vec::new();
    for mut r in rounds {
        if by_duration && r.iter().any(|j| j.est_secs.is_some()) {
            r.sort_by_key(|j| duration_key(j.est_secs, now - j.created_at));
        }
        out.extend(r);
    }
    out
}

/// One line's order: aged jobs by `created_at` (they skip the turns); then
/// workspaces round-robin (after the last placed), each workspace's own
/// sequence round-robin over its submitters (after the last placed
/// there), FIFO per submitter; inside each round the sooner expected end
/// first ([`flatten`]), so every workspace still gets one start a round.
fn line_order<'a>(now: i64, jobs: Vec<&'a QueuedJob>, turns: &Turns, by_duration: bool) -> Vec<&'a QueuedJob> {
    let (mut old, mut fresh): (Vec<&QueuedJob>, Vec<&QueuedJob>) = jobs.into_iter().partition(|j| aged(j, now));
    old.sort_by(fifo);
    fresh.sort_by(fifo);
    let wss = rotated(fresh.iter().map(|j| j.workspace_id.as_str()).collect(), turns.last_ws.as_deref());
    let mut per_ws: HashMap<&str, VecDeque<&QueuedJob>> = HashMap::new();
    for w in &wss {
        let mine: Vec<&QueuedJob> = fresh.iter().copied().filter(|j| j.workspace_id == *w).collect();
        let subs = rotated(mine.iter().map(|j| j.sub()).collect(), turns.last_submitter.get(*w).map(String::as_str));
        let mut by_sub: HashMap<&str, VecDeque<&QueuedJob>> = HashMap::new();
        for j in mine {
            by_sub.entry(j.sub()).or_default().push_back(j);
        }
        per_ws.insert(w, flatten(now, rounds(&subs, by_sub), by_duration).into());
    }
    let mut out = old;
    out.extend(flatten(now, rounds(&wss, per_ws), by_duration));
    out
}

/// The start order at `now`: CI by `created_at`; then Priority and
/// Standard alternating (after `turns.last_line`); then Batch. Each line
/// but CI by [`line_order`]. Positions follow this order.
pub fn order_with<'a>(now: i64, queue: &'a [QueuedJob], turns: &Turns) -> Vec<&'a QueuedJob> {
    order_opts(now, queue, turns, &Opts::default())
}

/// [`order_with`] with the duration rules on or off.
pub fn order_opts<'a>(now: i64, queue: &'a [QueuedJob], turns: &Turns, opts: &Opts) -> Vec<&'a QueuedJob> {
    let by = opts.by_duration;
    let of = |line: Line| queue.iter().filter(|j| j.tier.line() == line).collect::<Vec<&QueuedJob>>();
    let mut out = of(Line::Ci);
    out.sort_by(fifo);
    let mut pri: VecDeque<&QueuedJob> = line_order(now, of(Line::Priority), turns, by).into();
    let mut std: VecDeque<&QueuedJob> = line_order(now, of(Line::Standard), turns, by).into();
    let mut next = tiers::alternate_after(turns.last_line);
    while !pri.is_empty() || !std.is_empty() {
        let (a, b) = if next == Line::Priority { (&mut pri, &mut std) } else { (&mut std, &mut pri) };
        if let Some(j) = a.pop_front().or_else(|| b.pop_front()) {
            out.push(j);
        }
        next = if next == Line::Priority { Line::Standard } else { Line::Priority };
    }
    out.extend(line_order(now, of(Line::Batch), turns, by));
    out
}

/// [`order_with`] with only a workspace rotation (0.46.5's call).
pub fn order<'a>(now: i64, queue: &'a [QueuedJob], last_workspace: Option<&str>) -> Vec<&'a QueuedJob> {
    order_with(now, queue, &Turns::ws(last_workspace))
}

/// Why everything after a held head waits.
fn hold_reason(j: &QueuedJob, line: Line) -> Refusal {
    match line {
        Line::Ci => Refusal::new(tiers::codes::TIER_HOLD, "a CI job ahead of it takes the next free slot"),
        Line::Priority => Refusal::new(tiers::codes::TIER_HOLD, "a Priority job ahead of it takes the next free slot"),
        _ if j.exclusive => Refusal::new(refusal::WAITING_FOR_IDLE, "an exclusive job ahead of it waits for an idle node"),
        _ => Refusal::new(tiers::codes::TIER_HOLD, "a job ahead of it takes the next free slot"),
    }
}

/// Why everything after an hour-old job waiting for room waits (its wait
/// is bounded: design-compute-duration-aware-queue-v1).
fn aged_hold_reason() -> Refusal {
    Refusal::new(tiers::codes::TIER_HOLD, "a job that has waited over an hour takes the next free slot (jobs expected to end before it can start may still go)")
}

/// The words on a backfilled start.
fn backfill_words(est: Option<u64>, bound: Option<u64>) -> Refusal {
    let m = |s: u64| s.div_ceil(60).max(1);
    Refusal::new(
        BACKFILLED,
        format!(
            "started ahead of an older job that waits for room: expected ~{}m, and that job can't start for ~{}m",
            m(est.unwrap_or(0)),
            m(bound.unwrap_or(0))
        ),
    )
}

/// [`decide_with`] with only a workspace rotation and no per-submitter cap
/// (0.46.5's call).
pub fn decide(
    now: i64,
    queue: &[QueuedJob],
    last_workspace: Option<&str>,
    load: &Load,
    grant_max_parallel: &dyn Fn(&str) -> u32,
    offer: Option<&Offer>,
    controller_pause: Option<&str>,
) -> Decision {
    decide_with(now, queue, &Turns::ws(last_workspace), load, &Limits { grant_max_parallel, submitter_max_running: &|_| 0 }, offer, controller_pause)
}

/// The grant's caps, per workspace.
pub struct Limits<'a> {
    /// The grant's `max_parallel`.
    pub grant_max_parallel: &'a dyn Fn(&str) -> u32,
    /// The grant's `submitter_max_running` (0 = off; L3).
    pub submitter_max_running: &'a dyn Fn(&str) -> u32,
}

/// Decide one placement at `now` (server clock).
///
/// - `queue`: queued jobs on this node (any order).
/// - `turns`: who got the previous placements on this node.
/// - `caps`: the grant caps per workspace.
/// - `offer`: the node's last offer (`None` = offline).
/// - `controller_pause`: `Some("paused"|"draining")` when the controller
///   owner stopped new assignments.
pub fn decide_with(now: i64, queue: &[QueuedJob], turns: &Turns, load: &Load, caps: &Limits<'_>, offer: Option<&Offer>, controller_pause: Option<&str>) -> Decision {
    decide_opts(now, queue, turns, load, caps, offer, controller_pause, &Opts::default())
}

/// [`decide_with`] with the duration rules on or off.
#[allow(clippy::too_many_arguments)]
pub fn decide_opts(
    now: i64,
    queue: &[QueuedJob],
    turns: &Turns,
    load: &Load,
    caps: &Limits<'_>,
    offer: Option<&Offer>,
    controller_pause: Option<&str>,
    opts: &Opts,
) -> Decision {
    let grant_max_parallel = caps.grant_max_parallel;
    let jobs = order_opts(now, queue, turns, opts);
    let position: HashMap<&str, usize> = jobs.iter().enumerate().map(|(i, j)| (j.id.as_str(), i + 1)).collect();
    let mut waiting: BTreeMap<String, (usize, Refusal)> = BTreeMap::new();
    let wait_all = |why: Refusal, waiting: &mut BTreeMap<String, (usize, Refusal)>| {
        for j in &jobs {
            waiting.insert(j.id.clone(), (position[j.id.as_str()], why.clone()));
        }
    };
    if jobs.is_empty() {
        return Decision { place: None, waiting, backfill: None };
    }
    if let Some(p) = controller_pause {
        wait_all(Refusal::new(CONTROLLER_PAUSED, format!("the server's owner {p} this node")), &mut waiting);
        return Decision { place: None, waiting, backfill: None };
    }
    let Some(offer) = offer else {
        wait_all(Refusal::new("node_offline", "the node is offline; the job starts when it reconnects"), &mut waiting);
        return Decision { place: None, waiting, backfill: None };
    };
    // The soonest a job waiting for room can start: the first expected end
    // of a running job (known only when every running job's end is).
    let shadow = load.shadow();
    let mut place: Option<String> = None;
    let mut backfill: Option<Refusal> = None;
    // The hold (next free slot) and how long it leaves for backfill.
    let mut hold: Option<(Refusal, Option<u64>)> = None;
    let mut head_seen = false;
    // (workspace, submitter) pairs whose oldest Standard or Batch job was
    // already looked at (strict FIFO per submitter inside a workspace),
    // and whether that one waits for room (then a newer one may backfill)
    // and is auto (then a newer auto one may start here now).
    let mut seen: HashMap<(&str, &str, Line), (bool, bool)> = HashMap::new();
    for j in &jobs {
        let pos = position[j.id.as_str()];
        // A job over the node's caps can never start: report it (the
        // daemon fails it) and leave it out, so it never holds the jobs
        // behind it.
        if let Some(r) = never_fits(offer, j) {
            waiting.insert(j.id.clone(), (pos, r));
            continue;
        }
        let is_head = !std::mem::replace(&mut head_seen, true);
        let line = j.tier.line();
        let key = (j.workspace_id.as_str(), j.sub(), line);
        let fifo_line = matches!(line, Line::Standard | Line::Batch);
        // Backfill: past a waiting job only when this one is expected to
        // end before that one can start (it never delays it).
        let bound = hold.as_ref().map_or(shadow, |(_, b)| *b);
        let may_pass = opts.by_duration && ends_within(j.est_secs, bound);
        let mut passing = false;
        if let Some((h, _)) = &hold {
            if !may_pass {
                waiting.insert(j.id.clone(), (pos, h.clone()));
                if fifo_line {
                    seen.entry(key).or_insert((true, j.auto));
                }
                continue;
            }
            passing = true;
        }
        let first_of_key = !fifo_line || !seen.contains_key(&key);
        if fifo_line {
            match seen.get(&key) {
                None => {
                    seen.insert(key, (false, j.auto));
                }
                Some(&(older_waits_for_room, _)) if older_waits_for_room && may_pass => passing = true,
                // Per node, not global (the Gardener 11-24): an auto job
                // never waits here behind its submitter's older auto job
                // that only waits for room here (that one may go to another
                // node; this one fits now). Its wait stays bounded by the
                // hour-old hold. A pinned job keeps strict FIFO.
                Some(&(true, true)) if j.auto && opts.auto_passes_room_wait => {}
                Some(_) => {
                    waiting.insert(j.id.clone(), (pos, Refusal::new("behind_older_job", "an older job from the same submitter goes first")));
                    continue;
                }
            }
        }
        let verdict = match refusal::offer_refusal(offer, load.total(), load.exclusive_running, &ask(j)) {
            Some(r) => Err(with_numbers(r, offer, j, load.total())),
            None if !within_grant(j, load, grant_max_parallel) => Err(grant_full()),
            None if !within_submitter_cap(j, load, caps.submitter_max_running) => Err(submitter_full(j, caps.submitter_max_running)),
            // L1: Batch only on an idle node, and only when nothing else
            // is placed now (one at a time).
            None if line == Line::Batch && (load.total() > 0 || place.is_some()) => Err(Refusal::new(
                super::proto::share::blocked::BATCH_WINDOW,
                super::share::BATCH_WAIT,
            )),
            None => Ok(()),
        };
        match verdict {
            Ok(()) if place.is_none() => {
                place = Some(j.id.clone());
                if passing {
                    backfill = Some(backfill_words(j.est_secs, bound));
                }
            }
            Ok(()) => {
                waiting.insert(j.id.clone(), (pos, Refusal::new("next_in_turn", "next in turn")));
            }
            Err(r) => {
                let room = tiers::waits_for_room(&r.code);
                if room && fifo_line && first_of_key {
                    seen.insert(key, (true, j.auto));
                }
                // Next free slot: only while it waits for room, never for a
                // refusal that could last (T3); CI and Priority, and an
                // exclusive job at the head of the order. A job passing a
                // hold never sets one of its own.
                if room && hold.is_none() && !passing {
                    if line.holds() || (is_head && j.exclusive && line != Line::Batch) {
                        hold = Some((hold_reason(j, line), shadow));
                    } else if opts.by_duration && line == Line::Standard && aged(j, now) && load.total() > 0 {
                        // An hour-old Standard job whose room this server's
                        // running jobs hold: bounded wait. Unknown ends:
                        // the idle bound stands in for backfill.
                        hold = Some((aged_hold_reason(), Some(shadow.unwrap_or(AGED_IDLE_BOUND_SECS))));
                    }
                }
                waiting.insert(j.id.clone(), (pos, r));
            }
        }
    }
    Decision { place, waiting, backfill }
}

fn within_grant(j: &QueuedJob, load: &Load, cap: &dyn Fn(&str) -> u32) -> bool {
    load.running_by_workspace.get(&j.workspace_id).copied().unwrap_or(0) < cap(&j.workspace_id).max(1)
}

/// L3: the per-submitter cap (0 = off); CI never counts or waits.
fn within_submitter_cap(j: &QueuedJob, load: &Load, cap: &dyn Fn(&str) -> u32) -> bool {
    let c = cap(&j.workspace_id);
    c == 0 || j.tier == Tier::Ci || load.running_by_submitter.get(&(j.workspace_id.clone(), j.sub().to_string())).copied().unwrap_or(0) < c
}

fn submitter_full(j: &QueuedJob, cap: &dyn Fn(&str) -> u32) -> Refusal {
    Refusal::new(
        super::proto::share::blocked::SUBMITTER_RUNNING_FULL,
        format!("this submitter already runs {} job(s) here (the grant's per-submitter cap); jobs behind it may start first", cap(&j.workspace_id)),
    )
}

fn grant_full() -> Refusal {
    Refusal::new(GRANT_PARALLEL_FULL, "this workspace already runs as many jobs on the node as its grant allows")
}

/// `--any`: among candidate nodes whose offer takes the job now, prefer
/// the one with a warm slot for `project` at `commit`, then any slot
/// for the project, then the most free CPU. `project` matches a node's
/// slots by the warm folder key or the plain project key (0.46.20). Pure.
pub fn pick_any<'a>(
    candidates: &'a [(String, Offer, Load)],
    project: Option<&super::proto::cache::ProjectSlotKey>,
    commit: Option<&str>,
    job: &QueuedJob,
) -> Option<&'a str> {
    let mut best: Option<(&str, (u8, u64))> = None;
    for (id, offer, load) in candidates {
        if refusal::offer_refusal(offer, load.total(), load.exclusive_running, &ask(job)).is_some() {
            continue;
        }
        let score = (warmth(offer, project, commit), offer.free.cpu_millis);
        if best.is_none_or(|(_, b)| score > b) {
            best = Some((id.as_str(), score));
        }
    }
    best.map(|(id, _)| id)
}

/// `--any` when no candidate takes the job now: the node to queue it on.
/// Only a node whose caps can fit the job (see [`never_fits`]) — a job
/// queued where it can never start would hold every later job from its
/// workspace there. Warmest first, then the biggest CPU cap. `None` = no
/// candidate could ever run it. Pure.
pub fn pick_any_queue<'a>(
    candidates: &'a [(String, Offer, Load)],
    project: Option<&super::proto::cache::ProjectSlotKey>,
    commit: Option<&str>,
    job: &QueuedJob,
) -> Option<&'a str> {
    let mut best: Option<(&str, (u8, u64))> = None;
    for (id, offer, _) in candidates {
        if never_fits(offer, job).is_some() {
            continue;
        }
        let score = (warmth(offer, project, commit), offer.caps.cpu_millis);
        if best.is_none_or(|(_, b)| score > b) {
            best = Some((id.as_str(), score));
        }
    }
    best.map(|(id, _)| id)
}

/// 2 = an idle slot for the project at `commit`, 1 = an idle slot for the
/// project, 0 = none.
fn warmth(offer: &Offer, project: Option<&super::proto::cache::ProjectSlotKey>, commit: Option<&str>) -> u8 {
    let Some(key) = project else { return 0 };
    let slots: Vec<_> = offer.slots.iter().filter(|s| key.matches(&s.project_key) && !s.busy).collect();
    if commit.is_some() && slots.iter().any(|s| s.last_sha.as_deref() == commit) {
        2
    } else if !slots.is_empty() {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compute::proto::frames::{Availability, Caps, Control, Free, SlotInfo};

    fn offer(parallel: u32) -> Offer {
        Offer {
            share: None,
            revision: 1,
            control: Control::Active,
            control_by: None,
            control_at: None,
            availability: Availability { ok: true, reasons: vec![] },
            caps: Caps { cpu_millis: 8000, mem_bytes: 16 << 30, disk_budget_bytes: 100 << 30, hard: true, gpus: 0 },
            free: Free { cpu_millis: 8000, mem_bytes: 16 << 30, disk_free_bytes: 500 << 30, gpus: 0 },
            slots: vec![],
            running: 0,
            parallel_max: parallel,
            refusal: None,
            labels: BTreeMap::new(),
            tools: BTreeMap::from([("git".into(), "2".into())]),
            protocol: crate::compute::proto::PROTOCOL,
            boot_id: "b".into(),
            ledger_id: "l".into(),
            node_version: "0.1.0".into(),
            features: Vec::new(), host: None, pkg: None, sim: None,
        }
    }

    /// "Now" for tests whose jobs are all fresh (created at small times).
    const T0: i64 = 0;

    fn job(id: &str, ws: &str, at: i64) -> QueuedJob {
        QueuedJob { id: id.into(), workspace_id: ws.into(), created_at: at, exclusive: false, cpu_millis: None, mem_bytes: None, disk_bytes: 0, needs_git: true, tier: Tier::Normal, submitter: None, gpus: 0, est_secs: None, auto: false }
    }

    fn tiered(id: &str, ws: &str, at: i64, tier: Tier) -> QueuedJob {
        QueuedJob { tier, ..job(id, ws, at) }
    }

    fn cap1(_: &str) -> u32 {
        1
    }

    #[test]
    fn fifo_within_a_workspace_and_round_robin_across() {
        let q = vec![job("a1", "A", 1), job("a2", "A", 2), job("b1", "B", 3)];
        let d = decide(T0, &q, None, &Load::default(), &cap1, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("a1"));
        // A just got a placement → B is next even though a2 is older.
        let q2 = vec![job("a2", "A", 2), job("b1", "B", 3)];
        let d = decide(T0, &q2, Some("A"), &Load::default(), &cap1, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("b1"));
        assert_eq!(d.waiting["a2"].1.code, "next_in_turn");
    }

    #[test]
    fn caps_and_reasons() {
        let q = vec![job("a1", "A", 1), job("b1", "B", 2)];
        let mut load = Load::default();
        load.running_by_workspace.insert("A".into(), 1);
        // Node parallel 2, A at its grant cap of 1 → B goes.
        let d = decide(T0, &q, None, &load, &cap1, Some(&offer(2)), None);
        assert_eq!(d.place.as_deref(), Some("b1"));
        assert_eq!(d.waiting["a1"].1.code, GRANT_PARALLEL_FULL);
        // Node full.
        load.running_by_workspace.insert("B".into(), 1);
        let d = decide(T0, &q, None, &load, &|_| 5, Some(&offer(2)), None);
        assert_eq!(d.place, None);
        assert_eq!(d.waiting["a1"].1.code, refusal::PARALLEL_FULL);
        assert_eq!(d.waiting["b1"].0, 2, "position is global FIFO order");
    }

    #[test]
    fn resource_limit_message_has_numbers() {
        let mut big = job("a1", "A", 1);
        big.mem_bytes = Some(6 << 30);
        big.cpu_millis = Some(4000);
        let mut o = offer(4);
        o.caps = Caps { cpu_millis: 6000, mem_bytes: 12 << 30, disk_budget_bytes: 100 << 30, hard: true, gpus: 0 };
        o.free = Free { cpu_millis: 3000, mem_bytes: (42 << 30) / 10, disk_free_bytes: 500 << 30, gpus: 0 };
        let mut load = Load::default();
        load.running_by_workspace.insert("B".into(), 1);
        let d = decide(T0, &[big.clone()], None, &load, &|_| 4, Some(&o), None);
        assert_eq!(d.place, None);
        let (pos, r) = &d.waiting["a1"];
        assert_eq!((*pos, r.code.as_str()), (1, refusal::LOCAL_RESOURCE_LIMIT));
        assert_eq!(r.message, "asks 6.0 GB and 4 CPUs; 4.2 GB of 12 GB and 3 of 6 CPUs free; 1 running");
        // Memory only: just that in the ask.
        let mut mem_only = job("m1", "A", 1);
        mem_only.mem_bytes = Some(5 << 30);
        let r = with_numbers(Refusal::new(refusal::LOCAL_RESOURCE_LIMIT, "x"), &o, &mem_only, 0);
        assert!(r.message.starts_with("asks 5.0 GB; "), "{}", r.message);
        // Other refusals are untouched.
        let r = with_numbers(Refusal::new(refusal::PARALLEL_FULL, "full"), &o, &big, 1);
        assert_eq!((r.code.as_str(), r.message.as_str()), (refusal::PARALLEL_FULL, "full"));
    }

    #[test]
    fn offline_paused_and_node_refusals_pass_through() {
        let q = vec![job("a1", "A", 1)];
        assert_eq!(decide(T0, &q, None, &Load::default(), &cap1, None, None).waiting["a1"].1.code, "node_offline");
        assert_eq!(
            decide(T0, &q, None, &Load::default(), &cap1, Some(&offer(1)), Some("paused")).waiting["a1"].1.code,
            CONTROLLER_PAUSED
        );
        let mut o = offer(1);
        o.control = Control::Draining;
        assert_eq!(decide(T0, &q, None, &Load::default(), &cap1, Some(&o), None).waiting["a1"].1.code, refusal::LOCAL_DRAINING);
        let mut o = offer(1);
        o.refusal = Some(Refusal::new(refusal::FOREIGN_LOCK, "sew"));
        assert_eq!(decide(T0, &q, None, &Load::default(), &cap1, Some(&o), None).waiting["a1"].1.code, refusal::FOREIGN_LOCK);
    }

    #[test]
    fn oldest_exclusive_job_holds_the_node_until_idle() {
        let mut ex = job("x", "A", 1);
        ex.exclusive = true;
        let q = vec![ex.clone(), job("b1", "B", 2)];
        let mut load = Load::default();
        load.running_by_workspace.insert("C".into(), 1);
        let d = decide(T0, &q, None, &load, &|_| 5, Some(&offer(4)), None);
        assert_eq!(d.place, None, "nothing starts while the exclusive job waits for idle");
        assert_eq!(d.waiting["x"].1.code, refusal::WAITING_FOR_IDLE);
        assert_eq!(d.waiting["b1"].1.code, refusal::WAITING_FOR_IDLE);
        let d = decide(T0, &q, None, &Load::default(), &|_| 5, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("x"));
        // While it runs, nothing else starts.
        let mut running = Load::default();
        running.running_by_workspace.insert("A".into(), 1);
        running.exclusive_running = true;
        let d = decide(T0, &[job("b1", "B", 2)], Some("A"), &running, &|_| 5, Some(&offer(4)), None);
        assert_eq!(d.place, None);
        assert_eq!(d.waiting["b1"].1.code, refusal::EXCLUSIVE_RUNNING);
    }

    /// No starvation: 10k random submissions across 5 workspaces with one
    /// slot; every workspace's wait (in placements) stays bounded by the
    /// number of active workspaces, and every job eventually runs in FIFO
    /// order within its workspace.
    #[test]
    fn no_starvation_over_random_submissions() {
        let mut seed: u64 = 0x9e3779b97f4a7c15;
        let mut rand = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut queue: Vec<QueuedJob> = Vec::new();
        let mut last: Option<String> = None;
        let mut placed_order: HashMap<String, Vec<i64>> = HashMap::new();
        let mut since_served: HashMap<String, u32> = HashMap::new();
        let mut t = 0i64;
        let mut submitted = 0;
        let mut placed = 0;
        while submitted < 10_000 || !queue.is_empty() {
            // Up to 3 submissions per step, skewed toward workspace 0.
            if submitted < 10_000 {
                for _ in 0..(rand() % 4) {
                    let w = match rand() % 10 {
                        0..=5 => 0,
                        n => (n - 5) as usize,
                    };
                    t += 1;
                    queue.push(job(&format!("j{t}"), &format!("w{w}"), t));
                    submitted += 1;
                }
            }
            let d = decide(T0, &queue, last.as_deref(), &Load::default(), &cap1, Some(&offer(1)), None);
            let Some(id) = d.place else { continue };
            let i = queue.iter().position(|j| j.id == id).unwrap();
            let j = queue.remove(i);
            placed += 1;
            placed_order.entry(j.workspace_id.clone()).or_default().push(j.created_at);
            // Count placements each workspace with queued work sat through.
            let waiting_ws: std::collections::HashSet<String> = queue.iter().map(|q| q.workspace_id.clone()).collect();
            for w in 0..5 {
                let w = format!("w{w}");
                if w == j.workspace_id || !waiting_ws.contains(&w) {
                    since_served.insert(w, 0);
                } else {
                    *since_served.entry(w).or_insert(0) += 1;
                }
            }
            for (ws, waited) in &since_served {
                assert!(*waited <= 4, "workspace {ws} waited {waited} placements with work queued");
            }
            last = Some(j.workspace_id);
        }
        assert_eq!(placed, submitted);
        for (ws, order) in placed_order {
            assert!(order.windows(2).all(|w| w[0] < w[1]), "{ws} not FIFO");
        }
    }

    #[test]
    fn any_prefers_warm_slot_then_free_cpu() {
        let mut warm = offer(2);
        warm.free.cpu_millis = 1000;
        warm.slots = vec![SlotInfo { project_key: "pk".into(), slot: 1, busy: false, last_sha: Some("c1".into()) }];
        let mut big = offer(2);
        big.free.cpu_millis = 32000;
        let mut paused = offer(2);
        paused.control = Control::Paused;
        let cands = vec![
            ("big".to_string(), big, Load::default()),
            ("warm".to_string(), warm, Load::default()),
            ("paused".to_string(), paused, Load::default()),
        ];
        let j = job("j", "A", 1);
        // An older node lists the slot under the plain project key.
        let pk = crate::compute::proto::cache::ProjectSlotKey::new(Some(&"f".repeat(64)), "A", "pk");
        assert_eq!(pick_any(&cands, Some(&pk), Some("c1"), &j), Some("warm"));
        assert_eq!(pick_any(&cands, None, None, &j), Some("big"));
        assert_eq!(pick_any(&cands[2..], None, None, &j), None);
    }

    /// 0.46.20: a node names a project's slots by its warm folder key
    /// (server fingerprint, workspace, project key): that slot is warm for
    /// the project; another workspace's folder with the same key is not.
    #[test]
    fn any_finds_a_warm_slot_named_by_the_folder_key() {
        use crate::compute::proto::cache::{warm_folder_key, ProjectSlotKey};
        let fp = "f".repeat(64);
        let mut warm = offer(2);
        warm.free.cpu_millis = 1000;
        warm.slots = vec![SlotInfo { project_key: warm_folder_key(&fp, "A", "pk"), slot: 1, busy: false, last_sha: Some("c1".into()) }];
        let mut other_ws = offer(2);
        other_ws.free.cpu_millis = 2000;
        other_ws.slots = vec![SlotInfo { project_key: warm_folder_key(&fp, "B", "pk"), slot: 1, busy: false, last_sha: Some("c1".into()) }];
        let mut big = offer(2);
        big.free.cpu_millis = 32000;
        let cands = vec![
            ("big".to_string(), big, Load::default()),
            ("other_ws".to_string(), other_ws, Load::default()),
            ("warm".to_string(), warm, Load::default()),
        ];
        let j = job("j", "A", 1);
        assert_eq!(pick_any(&cands, Some(&ProjectSlotKey::new(Some(&fp), "A", "pk")), Some("c1"), &j), Some("warm"));
        assert_eq!(pick_any_queue(&cands, Some(&ProjectSlotKey::new(Some(&fp), "A", "pk")), Some("c1"), &j), Some("warm"));
        assert_eq!(pick_any(&cands, Some(&ProjectSlotKey::new(None, "A", "pk")), Some("c1"), &j), Some("big"), "no fingerprint: plain keys only");
    }

    fn small(mem_gb: u64) -> Offer {
        let mut o = offer(2);
        o.caps.mem_bytes = mem_gb << 30;
        o.free.mem_bytes = mem_gb << 30;
        o
    }

    fn mem_job(id: &str, ws: &str, at: i64, gb: u64) -> QueuedJob {
        let mut j = job(id, ws, at);
        j.mem_bytes = Some(gb << 30);
        j
    }

    /// rig1-mac (2 GB caps) took a --mem 4G job from --any and held it at
    /// position 1 forever; every later job from the workspace waited behind it.
    #[test]
    fn never_fits_compares_against_the_node_caps_not_free() {
        assert_eq!(never_fits(&small(2), &mem_job("j", "A", 1, 4)).expect("over caps").code, EXCEEDS_NODE_CAPS);
        assert_eq!(never_fits(&small(6), &mem_job("j", "A", 1, 4)), None);
        // Busy (no free memory now) but within caps: it can start later.
        let mut busy = small(6);
        busy.free.mem_bytes = 0;
        assert_eq!(never_fits(&busy, &mem_job("j", "A", 1, 4)), None);
        let mut cpu = job("j", "A", 1);
        cpu.cpu_millis = Some(16_000);
        assert_eq!(never_fits(&offer(2), &cpu).expect("over cpu caps").code, EXCEEDS_NODE_CAPS);
        // A node that reports no caps never refuses on them.
        let mut unknown = small(0);
        unknown.caps.cpu_millis = 0;
        assert_eq!(never_fits(&unknown, &cpu), None);
        assert_eq!(never_fits(&unknown, &mem_job("j", "A", 1, 4)), None);
    }

    #[test]
    fn any_queues_only_where_the_job_can_ever_fit() {
        let mut busy6 = small(6);
        busy6.free.mem_bytes = 1 << 30;
        let cands = vec![
            ("rig1-mac".to_string(), small(2), Load::default()),
            ("rig2-mac".to_string(), busy6, Load::default()),
        ];
        let j = mem_job("j", "A", 1, 4);
        assert_eq!(pick_any(&cands, None, None, &j), None, "nothing takes it now");
        assert_eq!(pick_any_queue(&cands, None, None, &j), Some("rig2-mac"));
        assert_eq!(pick_any_queue(&cands[..1], None, None, &j), None, "no node could ever run it");
        // A job that fits now still goes where it runs now.
        let fits = vec![("rig1-mac".to_string(), small(2), Load::default()), ("rig3-mac".to_string(), small(6), Load::default())];
        assert_eq!(pick_any(&fits, None, None, &j), Some("rig3-mac"));
    }

    #[test]
    fn a_job_over_the_node_caps_never_blocks_the_jobs_behind_it() {
        let q = vec![mem_job("big", "A", 1, 4), job("a2", "A", 2), job("a3", "A", 3)];
        let d = decide(T0, &q, None, &Load::default(), &cap1, Some(&small(2)), None);
        assert_eq!(d.place.as_deref(), Some("a2"));
        let (pos, why) = d.waiting.get("big").expect("big is reported");
        assert_eq!((*pos, why.code.as_str()), (1, EXCEEDS_NODE_CAPS));
        assert_eq!(d.waiting.get("a3").expect("a3 waits").1.code, "behind_older_job");
        // Same for an exclusive job over the caps.
        let mut ex = mem_job("ex", "A", 1, 4);
        ex.exclusive = true;
        let d = decide(T0, &[ex, job("b1", "B", 2)], None, &Load::default(), &cap1, Some(&small(2)), None);
        assert_eq!(d.place.as_deref(), Some("b1"));
        assert_eq!(d.waiting.get("ex").expect("ex is reported").1.code, EXCEEDS_NODE_CAPS);
    }

    // ── tiers (prd-compute-job-tiers-v1, solo nodes) ──────────────────

    #[test]
    fn a_solo_node_orders_ci_then_priority_then_normal() {
        let q = vec![job("n", "A", 1), tiered("p", "B", 2, Tier::Priority), tiered("c", "C", 3, Tier::Ci)];
        let d = decide(T0, &q, None, &Load::default(), &cap1, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("c"));
        assert_eq!(d.waiting["p"].0, 2);
        assert_eq!(d.waiting["n"].0, 3, "positions follow the tier order, not created_at");
        assert_eq!(order(T0, &q, None).iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), vec!["c", "p", "n"]);
    }

    /// R1 "next free slot": a CI or Priority head that waits for room holds
    /// every later start, even a small job that fits now.
    #[test]
    fn a_ci_or_priority_head_waiting_for_room_holds_the_node() {
        for tier in [Tier::Ci, Tier::Priority] {
            let mut o = offer(4);
            o.free.cpu_millis = 2000;
            let mut head = tiered("head", "A", 5, tier);
            head.cpu_millis = Some(4000);
            let mut load = Load::default();
            load.running_by_workspace.insert("C".into(), 1);
            let d = decide(T0, &[head, job("small", "B", 1)], None, &load, &|_| 5, Some(&o), None);
            assert_eq!(d.place, None, "{tier:?}: nothing starts ahead of it");
            assert_eq!(d.waiting["head"].1.code, refusal::LOCAL_RESOURCE_LIMIT);
            assert_eq!(d.waiting["small"].1.code, tiers::codes::TIER_HOLD);
        }
        // A Normal head in the same spot: the small job goes (no hold on solo).
        let mut o = offer(4);
        o.free.cpu_millis = 2000;
        let mut head = job("head", "A", 1);
        head.cpu_millis = Some(4000);
        let d = decide(T0, &[head, job("small", "B", 2)], None, &Load::default(), &|_| 5, Some(&o), None);
        assert_eq!(d.place.as_deref(), Some("small"));
    }

    /// T3: a CI head refused for anything but room (its grant's cap, a
    /// missing tool, a per-job disk ask) never holds the node.
    #[test]
    fn a_ci_head_refused_for_a_lasting_reason_never_holds_the_node() {
        let mut load = Load::default();
        load.running_by_workspace.insert("A".into(), 1);
        let d = decide(T0, &[tiered("ci", "A", 1, Tier::Ci), job("b", "B", 2)], None, &load, &cap1, Some(&offer(4)), None);
        assert_eq!(d.waiting["ci"].1.code, GRANT_PARALLEL_FULL);
        assert_eq!(d.place.as_deref(), Some("b"), "the grant's cap is the workspace's limit, not the node's room");
        let mut no_git = offer(4);
        no_git.tools.clear();
        let mut plain = job("b", "B", 2);
        plain.needs_git = false;
        let d = decide(T0, &[tiered("ci", "A", 1, Tier::Ci), plain.clone()], None, &Load::default(), &cap1, Some(&no_git), None);
        assert_eq!(d.waiting["ci"].1.code, refusal::TOOL_MISSING);
        assert_eq!(d.place.as_deref(), Some("b"), "a missing tool would hold the node forever");
        let mut disk = offer(4);
        disk.free.disk_free_bytes = 1 << 30;
        let mut p = tiered("p", "A", 1, Tier::Priority);
        p.disk_bytes = 10 << 30;
        let d = decide(T0, &[p, plain], None, &Load::default(), &cap1, Some(&disk), None);
        assert_eq!(d.waiting["p"].1.code, refusal::DISK_LOW);
        assert_eq!(d.place.as_deref(), Some("b"));
    }

    /// T5: an hour-old Normal job ranks above fresh Normal work and below
    /// Priority; on a solo node it never holds (Normal's rule), and strict
    /// FIFO inside its workspace still applies.
    #[test]
    fn aged_normal_ranks_below_priority_and_never_holds_a_solo_node() {
        let now = 10_000;
        let aged = job("aged", "A", now - 3600);
        let fresh = job("fresh", "B", now - 10);
        let p = tiered("p", "C", now - 1, Tier::Priority);
        let q = vec![fresh.clone(), aged.clone(), p];
        assert_eq!(order(now, &q, Some("A")).iter().map(|j| j.id.as_str()).collect::<Vec<_>>(), vec!["p", "aged", "fresh"]);
        let d = decide(now, &[fresh.clone(), aged.clone()], Some("A"), &Load::default(), &cap1, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("aged"), "aged beats the workspace turn");
        let mut o = offer(4);
        o.free.cpu_millis = 2000;
        let mut big = aged;
        big.cpu_millis = Some(4000);
        let d = decide(now, &[big, fresh], None, &Load::default(), &cap1, Some(&o), None);
        assert_eq!(d.place.as_deref(), Some("fresh"), "an old Normal job never drains a node");
        let mut a1 = job("a1", "A", now - 7200);
        a1.cpu_millis = Some(4000);
        let d = decide(now, &[a1, job("a2", "A", now - 3700)], None, &Load::default(), &cap1, Some(&o), None);
        assert_eq!(d.place, None);
        assert_eq!(d.waiting["a2"].1.code, "behind_older_job");
    }

    /// An exclusive Normal job waiting for idle no longer holds a CI job
    /// back: CI heads the order and the exclusive one waits behind it.
    #[test]
    fn an_exclusive_normal_job_never_blocks_ci() {
        let mut ex = job("ex", "A", 1);
        ex.exclusive = true;
        let mut load = Load::default();
        load.running_by_workspace.insert("C".into(), 1);
        let d = decide(T0, &[ex, tiered("ci", "B", 2, Tier::Ci)], None, &load, &|_| 5, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("ci"));
        assert_eq!(d.waiting["ex"].1.code, refusal::WAITING_FOR_IDLE);
        assert_eq!(d.waiting["ex"].0, 2);
    }

    fn by(id: &str, ws: &str, at: i64, sub: &str, tier: Tier) -> QueuedJob {
        QueuedJob { submitter: Some(sub.into()), tier, ..job(id, ws, at) }
    }

    fn ids(v: &[&QueuedJob]) -> Vec<String> {
        v.iter().map(|j| j.id.clone()).collect()
    }

    /// The airport (Rosson 10-28) on a solo node: CI, then Priority and
    /// Standard alternating (after the line placed last), then Batch.
    #[test]
    fn priority_and_standard_alternate_on_a_solo_node() {
        let q = vec![
            by("p1", "A", 1, "a", Tier::Priority),
            by("p2", "A", 2, "a", Tier::Priority),
            by("s1", "A", 3, "a", Tier::Normal),
            by("s2", "A", 4, "a", Tier::Normal),
            by("b1", "A", 0, "a", Tier::Batch),
            by("ci", "A", 9, "a", Tier::Ci),
        ];
        assert_eq!(ids(&order_with(T0, &q, &Turns::default())), vec!["ci", "p1", "s1", "p2", "s2", "b1"]);
        let after_p = Turns { last_line: Some(Line::Priority), ..Default::default() };
        assert_eq!(ids(&order_with(T0, &q, &after_p)), vec!["ci", "s1", "p1", "s2", "p2", "b1"]);
        // Placing follows the turns: after a Priority placement, Standard.
        let mut t = Turns::default();
        let q2: Vec<QueuedJob> = q.iter().filter(|j| j.tier != Tier::Ci).cloned().collect();
        let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
        let d = decide_with(T0, &q2, &t, &Load::default(), &caps, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("p1"));
        t.served(&q2[0]);
        let rest: Vec<QueuedJob> = q2.iter().filter(|j| j.id != "p1").cloned().collect();
        let mut load = Load::default();
        load.running_by_workspace.insert("A".into(), 1);
        let d = decide_with(T0, &rest, &t, &load, &caps, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("s1"), "Standard never starves behind a Priority burst");
        assert_eq!(d.waiting["b1"].1.code, "batch_window", "Batch waits for an idle node");
    }

    /// L1 on a solo node: Batch only when nothing runs and nothing else is
    /// placed; it never holds anyone.
    #[test]
    fn batch_waits_for_an_idle_solo_node() {
        let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
        let b = by("b", "A", 1, "a", Tier::Batch);
        let d = decide_with(T0, std::slice::from_ref(&b), &Turns::default(), &Load::default(), &caps, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("b"), "idle: it goes");
        let mut busy = Load::default();
        busy.running_by_workspace.insert("Z".into(), 1);
        let d = decide_with(T0, &[b.clone(), by("s", "A", 2, "a", Tier::Normal)], &Turns::default(), &busy, &caps, Some(&offer(4)), None);
        assert_eq!(d.place.as_deref(), Some("s"));
        assert_eq!(d.waiting["b"].1.code, "batch_window");
    }

    /// L4 on a solo node: submitters take turns inside a workspace (one
    /// builder's burst can't hold the others), FIFO per submitter; L3: the
    /// per-submitter cap, CI exempt.
    #[test]
    fn submitters_take_turns_and_the_cap_holds_one_builder() {
        let mut q: Vec<QueuedJob> = (0..4).map(|i| by(&format!("a{i}"), "W", i, "w/s/a", Tier::Normal)).collect();
        q.push(by("b0", "W", 10, "w/s/b", Tier::Normal));
        assert_eq!(ids(&order_with(T0, &q, &Turns::default()))[..3], ["a0", "b0", "a1"]);
        let mut t = Turns::ws(Some("W"));
        t.last_submitter.insert("W".into(), "w/s/a".into());
        assert_eq!(order_with(T0, &q, &t)[0].id, "b0", "after A, B's turn");
        // A runs 2; cap 2: A waits, B goes.
        let mut load = Load::default();
        load.running_by_workspace.insert("W".into(), 2);
        load.running_by_submitter.insert(("W".into(), "w/s/a".into()), 2);
        let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 2 };
        let d = decide_with(T0, &q, &Turns::default(), &load, &caps, Some(&offer(8)), None);
        assert_eq!(d.place.as_deref(), Some("b0"));
        assert_eq!(d.waiting["a0"].1.code, "submitter_running_full");
        // CI is never capped.
        let ci = by("ci", "W", 20, "w/s/a", Tier::Ci);
        let d = decide_with(T0, std::slice::from_ref(&ci), &Turns::default(), &load, &caps, Some(&offer(8)), None);
        assert_eq!(d.place.as_deref(), Some("ci"));
        // Off (0) by default.
        let off = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
        let d = decide_with(T0, &q, &Turns::default(), &load, &off, Some(&offer(8)), None);
        assert_eq!(d.place.as_deref(), Some("a0"));
    }

    // ── expected run time (design-compute-duration-aware-queue-v1) ──────

    fn timed(id: &str, ws: &str, at: i64, est: Option<u64>) -> QueuedJob {
        QueuedJob { est_secs: est, ..job(id, ws, at) }
    }

    fn gb(j: QueuedJob, gb: u64) -> QueuedJob {
        QueuedJob { mem_bytes: Some(gb << 30), ..j }
    }

    /// A node with 4 GB of 16 free, 2 of 4 slots running (workspace R),
    /// whose running jobs end in `left`.
    fn busy(left: &[Option<u64>]) -> (Offer, Load) {
        let mut o = offer(4);
        o.free.mem_bytes = 4 << 30;
        let mut load = Load::default();
        load.running_by_workspace.insert("R".into(), left.len() as u32);
        load.running_left = left.to_vec();
        (o, load)
    }

    fn decide_now(now: i64, q: &[QueuedJob], o: &Offer, load: &Load) -> Decision {
        decide_with(now, q, &Turns::default(), load, &Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 }, Some(o), None)
    }

    /// Inside a rotation round the sooner expected end goes first; a long
    /// job's key falls as it waits; with no estimate, today's rotation.
    #[test]
    fn shorter_expected_first_inside_a_round_and_a_long_job_rises_as_it_waits() {
        let now = 10_000;
        let q = vec![by("long", "W", now - 10, "w/s/a", Tier::Normal), by("short", "W", now - 5, "w/s/b", Tier::Normal)];
        assert_eq!(ids(&order_with(now, &q, &Turns::default())), ["long", "short"], "no estimates: the rotation (a before b)");
        let mut q2 = q.clone();
        q2[0].est_secs = Some(7200);
        q2[1].est_secs = Some(120);
        assert_eq!(ids(&order_with(now, &q2, &Turns::default())), ["short", "long"]);
        assert_eq!(ids(&order_opts(now, &q2, &Turns::default(), &Opts::today())), ["long", "short"], "off: today's order");
        // A job expected to take 1000 s that has waited 950 s (key 50) goes
        // before a fresh 120 s one.
        q2[0].est_secs = Some(1000);
        q2[0].created_at = now - 950;
        assert_eq!(ids(&order_with(now, &q2, &Turns::default())), ["long", "short"]);
        // Across workspaces too, and an unknown one counts as the average.
        let q3 = vec![timed("a", "A", now - 9, None), timed("b", "B", now - 8, Some(60)), timed("c", "C", now - 7, Some(3000))];
        assert_eq!(ids(&order_with(now, &q3, &Turns::default())), ["b", "a", "c"]);
        // FIFO per submitter stays: one submitter's newer short job never
        // jumps its own older long one in the order.
        let q4 = vec![
            QueuedJob { est_secs: Some(7200), ..by("a1", "W", now - 10, "w/s/a", Tier::Normal) },
            QueuedJob { est_secs: Some(60), ..by("a2", "W", now - 5, "w/s/a", Tier::Normal) },
        ];
        assert_eq!(ids(&order_with(now, &q4, &Turns::default())), ["a1", "a2"]);
    }

    /// Tiers stay as they are: CI first by arrival whatever its run time,
    /// a Priority job ahead of the Standard work it alternates with.
    #[test]
    fn ci_and_priority_stay_ahead_of_shorter_standard_work() {
        let now = 10_000;
        let q = vec![
            QueuedJob { est_secs: Some(9000), ..tiered("ci2", "A", now - 2, Tier::Ci) },
            QueuedJob { est_secs: Some(60), ..tiered("ci1", "A", now - 3, Tier::Ci) },
            QueuedJob { est_secs: Some(8000), ..tiered("p", "B", now - 1, Tier::Priority) },
            timed("s", "C", now - 9, Some(30)),
        ];
        assert_eq!(ids(&order_with(now, &q, &Turns::default())), ["ci1", "ci2", "p", "s"]);
    }

    /// With no estimate anywhere the order and the decision are exactly
    /// today's (the duration rules off), over many random queues.
    #[test]
    fn with_no_history_the_order_and_decisions_are_todays() {
        let mut seed: u64 = 0x2545f4914f6cdd1d;
        let mut rand = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let tiers = [Tier::Normal, Tier::Normal, Tier::Priority, Tier::Batch, Tier::Ci];
        for case in 0..300 {
            let now = 20_000;
            let n = 1 + (rand() % 12) as usize;
            let q: Vec<QueuedJob> = (0..n)
                .map(|i| {
                    let mut j = by(&format!("j{i}"), &format!("w{}", rand() % 3), now - (rand() % 8000) as i64, &format!("s{}", rand() % 3), tiers[(rand() % 5) as usize]);
                    j.mem_bytes = Some(((rand() % 14) + 1) << 30);
                    j
                })
                .collect();
            let turns = Turns { last_ws: Some(format!("w{}", rand() % 3)), ..Default::default() };
            let off = Opts::today();
            assert_eq!(ids(&order_with(now, &q, &turns)), ids(&order_opts(now, &q, &turns, &off)), "case {case}");
            let (o, mut load) = busy(&[Some(600), Some(900)]);
            if rand() % 2 == 0 {
                load.running_left.clear();
            }
            let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
            let on = decide_opts(now, &q, &turns, &load, &caps, Some(&o), None, &Opts::default());
            let today = decide_opts(now, &q, &turns, &load, &caps, Some(&o), None, &off);
            // The hour-old hold is the one new rule that needs no estimate:
            // compare queues where nothing has waited an hour.
            if q.iter().all(|j| !aged(j, now) || j.tier.line() != Line::Standard) {
                assert_eq!(on, today, "case {case}");
            }
        }
    }

    /// Backfill: a short job may start ahead of a CI job waiting for room
    /// only when it ends (with a quarter more) before the soonest end of
    /// what runs; unknown either way, it waits as today.
    #[test]
    fn short_jobs_backfill_around_a_held_head_only_when_they_end_first() {
        let now = 10_000;
        let head = gb(tiered("ci", "A", now - 100, Tier::Ci), 12);
        let (o, load) = busy(&[Some(1800), Some(2400)]);
        let short = |est| gb(timed("s", "B", now - 50, est), 2);
        let d = decide_now(now, &[head.clone(), short(Some(300))], &o, &load);
        assert_eq!(d.place.as_deref(), Some("s"), "{d:?}");
        let b = d.backfill.expect("marked as a backfill");
        assert_eq!(b.code, BACKFILLED);
        assert_eq!(b.message, "started ahead of an older job that waits for room: expected ~5m, and that job can't start for ~30m");
        assert_eq!(d.waiting["ci"].1.code, refusal::LOCAL_RESOURCE_LIMIT);
        for est in [Some(1500), None] {
            let d = decide_now(now, &[head.clone(), short(est)], &o, &load);
            assert_eq!(d.place, None, "est {est:?}: it could still be running when the CI job can start");
            assert_eq!(d.waiting["s"].1.code, tiers::codes::TIER_HOLD);
        }
        // A running job with no estimate: no shadow, no backfill.
        let (o2, load2) = busy(&[Some(1800), None]);
        assert_eq!(decide_now(now, &[head.clone(), short(Some(60))], &o2, &load2).place, None);
        // The duration rules off: today's hold.
        let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
        let off = decide_opts(now, &[head, short(Some(60))], &Turns::default(), &load, &caps, Some(&o), None, &Opts::today());
        assert_eq!(off.place, None);
    }

    /// "Never moves past" reframed: a newer job of the same submitter may
    /// start ahead of its older one only while that one waits for room and
    /// the newer one ends before it could start.
    #[test]
    fn a_newer_job_passes_its_own_older_one_only_when_it_cannot_delay_it() {
        let now = 10_000;
        let older = gb(QueuedJob { est_secs: Some(7200), ..by("a1", "W", now - 100, "w/s/a", Tier::Normal) }, 12);
        let newer = |est| gb(QueuedJob { est_secs: est, ..by("a2", "W", now - 50, "w/s/a", Tier::Normal) }, 2);
        let (o, load) = busy(&[Some(1800), Some(2400)]);
        let d = decide_now(now, &[older.clone(), newer(Some(300))], &o, &load);
        assert_eq!(d.place.as_deref(), Some("a2"));
        assert_eq!(d.backfill.map(|b| b.code), Some(BACKFILLED.to_string()));
        let d = decide_now(now, &[older.clone(), newer(None)], &o, &load);
        assert_eq!(d.place, None);
        assert_eq!(d.waiting["a2"].1.code, "behind_older_job");
        // The older one waits for a lasting reason (its grant cap), not
        // room: the newer one still waits behind it.
        let mut capped = load.clone();
        capped.running_by_workspace.insert("W".into(), 1);
        capped.running_left.push(Some(2000));
        let caps = Limits { grant_max_parallel: &|_| 1, submitter_max_running: &|_| 0 };
        let small_older = QueuedJob { mem_bytes: Some(2 << 30), ..older };
        let d = decide_with(now, &[small_older, newer(Some(300))], &Turns::default(), &capped, &caps, Some(&o), None);
        assert_eq!(d.waiting["a1"].1.code, GRANT_PARALLEL_FULL);
        assert_eq!(d.waiting["a2"].1.code, "behind_older_job");
    }

    /// An hour-old Standard job waiting for room this server's jobs hold
    /// takes the next free slot (bounded wait); jobs that end before it can
    /// start still go, and with unknown ends the 10-minute idle bound
    /// stands in, so the node isn't held idle long.
    #[test]
    fn an_hour_old_standard_job_holds_the_next_slot_with_bounded_backfill() {
        let now = 10_000;
        let big = gb(timed("big", "A", now - 4000, Some(3000)), 12);
        let fresh = |est| gb(timed("f", "B", now - 10, est), 2);
        let (o, load) = busy(&[Some(1800), Some(2400)]);
        let d = decide_now(now, &[big.clone(), fresh(None)], &o, &load);
        assert_eq!(d.place, None, "the hour-old job holds the slot");
        assert_eq!(d.waiting["f"].1.code, tiers::codes::TIER_HOLD);
        assert!(d.waiting["f"].1.message.contains("waited over an hour"), "{:?}", d.waiting["f"]);
        assert_eq!(decide_now(now, &[big.clone(), fresh(Some(1200))], &o, &load).place.as_deref(), Some("f"), "ends before the first slot frees");
        // Ends unknown: the idle bound (600 s): 300 s goes, 600 s waits.
        let (o2, load2) = busy(&[None, Some(2400)]);
        assert_eq!(decide_now(now, &[big.clone(), fresh(Some(300))], &o2, &load2).place.as_deref(), Some("f"));
        assert_eq!(decide_now(now, &[big.clone(), fresh(Some(600))], &o2, &load2).place, None);
        // Nothing of this server runs (the room is someone else's): no hold.
        let mut idle = o.clone();
        idle.running = 0;
        assert_eq!(decide_now(now, &[big, fresh(None)], &idle, &Load::default()).place.as_deref(), Some("f"));
    }

    /// Simulated: a big Standard job that needs the whole node's memory,
    /// under a stream of small 2–5 minute jobs from other submitters (one a
    /// minute for 3.5 h). Today it starts only once the stream stops; now
    /// within an hour plus the longest small job.
    #[test]
    fn a_long_jobs_wait_is_bounded_under_a_stream_of_short_jobs() {
        let run = |opts: Opts| -> Option<i64> {
            let mut q = vec![QueuedJob { est_secs: Some(1800), mem_bytes: Some(16 << 30), ..by("big", "W", 0, "w/s/big", Tier::Normal) }];
            let mut running: Vec<(i64, u64)> = Vec::new(); // end, mem GB
            let mut turns = Turns::default();
            let mut n = 0;
            for t in (0..4 * 3600).step_by(10) {
                running.retain(|r| r.0 > t);
                if t % 60 == 0 && t < 3 * 3600 + 1800 {
                    n += 1;
                    let est = 120 + (n % 4) * 60;
                    q.push(QueuedJob { est_secs: Some(est as u64), mem_bytes: Some(4 << 30), ..by(&format!("s{n}"), "W", t, &format!("w/s/{}", n % 6), Tier::Normal) });
                }
                loop {
                    let mut o = offer(4);
                    let used: u64 = running.iter().map(|r| r.1).sum();
                    o.free.mem_bytes = (16u64 << 30) - (used << 30);
                    let mut load = Load::default();
                    for r in &running {
                        *load.running_by_workspace.entry("W".into()).or_insert(0) += 1;
                        load.running_left.push(Some((r.0 - t).max(0) as u64));
                    }
                    let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
                    let d = decide_opts(t, &q, &turns, &load, &caps, Some(&o), None, &opts);
                    let Some(id) = d.place else { break };
                    let i = q.iter().position(|j| j.id == id).unwrap();
                    let j = q.remove(i);
                    if j.id == "big" {
                        return Some(t);
                    }
                    turns.served(&j);
                    running.push((t + j.est_secs.unwrap() as i64, j.mem_bytes.unwrap() >> 30));
                }
            }
            None
        };
        let today = run(Opts::today()).expect("it starts once the stream stops");
        assert!(today >= 3 * 3600 + 1800, "today: the stream holds it off until it stops ({today}s)");
        let started = run(Opts::default()).expect("it starts");
        assert!(started <= 3600 + 300 + 60, "it started at {started}s: an hour plus the longest small job (5 min), plus a step");
    }

    // ── per-node submitter order (the Gardener 11-24) ───────────────────

    /// One identity, several builders: a slow auto job waiting for room
    /// here never holds its submitter's younger auto job that fits now.
    /// A pinned job keeps strict FIFO, and 0.46.17's rules (off) don't.
    #[test]
    fn an_auto_job_never_waits_behind_its_submitters_auto_job_that_waits_for_room() {
        let now = 10_000;
        let auto = |j: QueuedJob| QueuedJob { auto: true, ..j };
        let older = gb(by("a1", "W", now - 100, "w/s/a", Tier::Normal), 12);
        let younger = gb(by("a2", "W", now - 50, "w/s/a", Tier::Normal), 2);
        let (o, load) = busy(&[None, None]);
        let d = decide_now(now, &[auto(older.clone()), auto(younger.clone())], &o, &load);
        assert_eq!(d.place.as_deref(), Some("a2"), "it fits now: it starts");
        assert_eq!(d.backfill, None, "not a backfill: the older one may start elsewhere");
        assert_eq!(d.waiting["a1"].1.code, refusal::LOCAL_RESOURCE_LIMIT);
        // Pinned on either side: strict FIFO, as before.
        for (a, b) in [(older.clone(), auto(younger.clone())), (auto(older.clone()), younger.clone())] {
            let d = decide_now(now, &[a, b], &o, &load);
            assert_eq!(d.place, None);
            assert_eq!(d.waiting["a2"].1.code, "behind_older_job");
        }
        // The older one waits for a lasting reason (its grant's cap): the
        // younger one would too, and waits behind it.
        let small_older = auto(QueuedJob { mem_bytes: Some(2 << 30), ..older.clone() });
        let mut capped = load.clone();
        capped.running_by_workspace.insert("W".into(), 1);
        capped.running_left.push(None);
        let caps = Limits { grant_max_parallel: &|_| 1, submitter_max_running: &|_| 0 };
        let d = decide_with(now, &[small_older, auto(younger.clone())], &Turns::default(), &capped, &caps, Some(&o), None);
        assert_eq!(d.waiting["a2"].1.code, "behind_older_job");
        // 0.46.17's rules: strict FIFO for auto jobs too.
        let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
        let d = decide_opts(now, &[auto(older), auto(younger)], &Turns::default(), &load, &caps, Some(&o), None, &Opts::today());
        assert_eq!(d.place, None);
    }

    /// Fairness between submitters still holds: after A's start, B's job
    /// goes first even though A's younger auto jobs fit now.
    #[test]
    fn submitters_still_take_turns_when_auto_jobs_pass_a_room_wait() {
        let now = 10_000;
        let auto = |id: &str, at: i64, sub: &str, mem: u64| QueuedJob { auto: true, ..gb(by(id, "W", now - at, sub, Tier::Normal), mem) };
        let q = vec![auto("a1", 300, "w/s/a", 12), auto("a2", 200, "w/s/a", 2), auto("a3", 100, "w/s/a", 2), auto("b1", 50, "w/s/b", 2)];
        let (o, load) = busy(&[None, None]);
        let mut turns = Turns::ws(Some("W"));
        turns.last_submitter.insert("W".into(), "w/s/a".into());
        let caps = Limits { grant_max_parallel: &|_| 9, submitter_max_running: &|_| 0 };
        let d = decide_with(now, &q, &turns, &load, &caps, Some(&o), None);
        assert_eq!(d.place.as_deref(), Some("b1"), "B's turn after A");
        // B started: A's next job that fits goes, past A's waiting one.
        let mut after_b = turns.clone();
        after_b.last_submitter.insert("W".into(), "w/s/b".into());
        let d = decide_with(now, &q[..3], &after_b, &load, &caps, Some(&o), None);
        assert_eq!(d.place.as_deref(), Some("a2"));
        assert_eq!(d.waiting["a3"].1.code, "next_in_turn");
    }
}

#[cfg(test)]
#[path = "scheduler_sim_tests.rs"]
mod sim_tests;
