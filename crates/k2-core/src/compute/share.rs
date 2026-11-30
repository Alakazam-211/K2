//! Shared nodes, server side (prd-compute-shared-queue-v1 §6, §7, §9).
//!
//! Pure rules the daemon's placement, sweeper, routes and CLI agree on.
//! The node is the truth for its queue and its servers; this server only
//! mirrors what the node's offer says about its own share
//! (`Offer.share`, protocol 3) and, on the owner server, the node's
//! server list (`servers.list`).
//!
//! **Solo nodes take none of these paths.** A node is "shared" for this
//! server only when its offer carries a share with `shared = true` and the
//! `queue` feature: then jobs go into the node's queue at once, `--any`
//! reads the node's quotes, and a queued job is moved only after the node
//! confirms a withdraw (V46). Anything else is today's code path.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::proto::frames::Offer;
use super::proto::share::{self, JobClass, Quote, Role, ServerStatus, ShareLimits, ShareView};
use crate::{cli_name, product_name};

/// The `--any` mover's damper (replaces V71's "at most twice in all"): a
/// job may be withdrawn again this long after a withdraw that moved it
/// (its new node gets a moment to start it)…
pub const MOVE_GAP_SECS: i64 = 30;
/// …and after a bounce (a withdraw whose job had to go back, because the
/// node it was meant for filled first) this long, doubling per bounce in a
/// row up to [`BOUNCE_MAX_SECS`]. A move resets the count. There is no
/// lifetime cap: the mover only withdraws for a node that can start the
/// job now, so a long wait never makes a job stop looking.
pub const BOUNCE_BASE_SECS: i64 = 60;
pub const BOUNCE_MAX_SECS: i64 = 300;
/// Shards over this many are `batch` (§7 rule 3).
pub const BATCH_SHARDS_OVER: u32 = 4;
/// Clock-skew note threshold (§14).
pub const SKEW_NOTE_SECS: i64 = 120;
/// The expiry note goes out this long before a share ends (§4.3).
pub const EXPIRY_NOTE_SECS: i64 = 24 * 3600;

/// Markers the server keeps in a node-queued job's `reason` while it waits
/// for the node's answer to an "only if not started" cancel (V57). The job
/// stays `assigned` + `node_queued` until the node answers.
pub mod pending {
    /// The `--any` mover asked the node to give the job back (§6 step 4).
    pub const WITHDRAW: &str = "withdraw_requested";
    /// `--queue-timeout` ran out on a node-queued job: withdraw, then fail.
    pub const TIMEOUT: &str = "withdraw_timeout";
    /// `k2 compute cancel` without `--force` on a node-queued job.
    pub const CANCEL: &str = "cancel_if_queued";
    /// Re-send (prd-compute-job-tiers-v2 L5, T24): the job's plan changed
    /// while it waited in the node's queue (its grant's cap, or a retier):
    /// withdraw it, then send it again to the SAME node with the fresh
    /// plan. Never a move: no `--any` move, no V71 count, no health strike.
    pub const RESEND: &str = "withdraw_resend";
    /// `k2 compute move` (0.46.17) asked the node to give back a job that
    /// waits in its own queue: back on this server it is placed again
    /// (`--auto`) or goes to the named node (`--to`, `JobCtl.pull`). The
    /// node gets the same "give it back if not started" cancel as a
    /// withdraw (protocol 3), so every shared node answers it.
    pub const PULL: &str = "pull_requested";

    pub fn any(reason: Option<&str>) -> bool {
        matches!(reason, Some(WITHDRAW) | Some(TIMEOUT) | Some(CANCEL) | Some(RESEND) | Some(PULL))
    }

    /// The cancel frame's reason that carries the ask: a person's no-force
    /// cancel is `if_queued`, every "give it back" is `withdraw`.
    pub fn frame_reason(marker: &str) -> &'static str {
        if marker == CANCEL {
            crate::compute::proto::frames::CANCEL_IF_QUEUED
        } else {
            crate::compute::proto::frames::CANCEL_WITHDRAW
        }
    }
}

/// A "give it back" ask the node hasn't answered in this long (while it
/// stays connected) is sent once more: the node answers from its ledger,
/// so a second ask is safe (an answer can be lost on a busy node).
pub const ASK_RESEND_SECS: i64 = 60;
/// …and after this long the controller settles it itself: the old
/// `(job, generation)` is fenced (a new generation), the node is told to
/// stop it (`superseded`), and the job goes where the ask meant it to.
/// A person's no-force cancel is never settled for them: it only says how
/// to end it (`--force`).
pub const ASK_SETTLE_SECS: i64 = 180;

/// This session's share on the node, when the node sent one.
pub fn view(offer: &Offer) -> Option<&ShareView> {
    offer.share.as_ref()
}

/// A Mac whose `no-lan` jobs get the internet through their own egress
/// proxy (`no-lan-proxy` feature, prd-compute-mac-no-lan-v1 §5.7). `None`
/// (no offer heard yet) is false.
pub fn no_lan_proxy(offer: Option<&Offer>) -> bool {
    offer.is_some_and(|o| o.features.iter().any(|f| f == share::FEATURE_NO_LAN_PROXY))
}

/// The node keeps a queue for this server (`queue` feature).
pub fn queue_on(offer: &Offer) -> bool {
    offer.features.iter().any(|f| f == share::FEATURE_QUEUE)
}

/// The node is shared right now: jobs go into its queue at once, and moves
/// need a confirmed withdraw. Solo nodes (no share, or `shared = false`)
/// keep today's path.
pub fn is_shared(offer: &Offer) -> bool {
    queue_on(offer) && view(offer).is_some_and(|v| v.shared)
}

/// Another server owns this node: this server never sends it node admin,
/// updates or health reads (V52).
pub fn is_tenant(offer: &Offer) -> bool {
    view(offer).is_some_and(|v| v.role == Role::Tenant)
}

/// The role an offer says (prd-macos-tenant-compute-v1 MT36): its share
/// view's when it has one; else `owner` when it lists a feature only the
/// owner's session ever gets (admin, health, self-update: V52, a tenant's
/// offer never carries them); else nothing (a solo 0.46.2 node: keep the
/// stored role). Only ever the node's word: `owner` here never promotes a
/// tenant row ([`super::store::NodeRow::owner_claim`]).
pub fn offer_role(offer: &Offer) -> Option<Role> {
    if let Some(v) = view(offer) {
        return Some(v.role);
    }
    let owner_only = [super::proto::admin::FEATURE_ADMIN, super::proto::admin::FEATURE_HEALTH, super::proto::admin::FEATURE_SELF_UPDATE];
    offer.features.iter().any(|f| owner_only.contains(&f.as_str())).then_some(Role::Owner)
}

// ── job tiers (prd-compute-job-tiers-v1) ─────────────────────────────

/// The node takes `Plan.tier` (protocol 5, feature `tiers`).
pub fn tiers_on(offer: &Offer) -> bool {
    offer.features.iter().any(|f| f == super::proto::tiers::FEATURE_TIERS)
}

/// May this server send CI to the node behind `offer`? Its share must allow
/// `gate` (T9: `top_class = gate` and `gate`). No share (a solo node
/// without `servers.toml`, or no offer yet): this server owns the node, so
/// yes; the grant's `allow_ci` is checked separately.
pub fn share_allows_ci(offer: Option<&Offer>) -> bool {
    offer.and_then(view).is_none_or(|v| v.limits.allows_class(JobClass::Gate))
}

/// Does this server's Priority count on the node behind `offer` (T7)?
/// `Some(false)` only when the node says so (`ShareView.priority`, a guest
/// share the node's owner didn't allow); no share = this server owns the
/// node = yes; a share from a node older than 0.46.5 says nothing (`None`).
pub fn priority_counts(offer: Option<&Offer>) -> Option<bool> {
    match offer.and_then(view) {
        None => Some(true),
        Some(v) => v.priority,
    }
}

/// The class the server sets from facts (§7 rule 3): `--gate` (where the
/// share allows it) is `gate`; `--detach`, a split run over
/// [`BATCH_SHARDS_OVER`] shards and soaks are `batch`; an attached run or
/// `--wait` is `interactive`.
pub fn class_for(gate: bool, detach: bool, shards: Option<u32>, soak: bool) -> JobClass {
    if gate {
        JobClass::Gate
    } else if detach || soak || shards.is_some_and(|n| n > BATCH_SHARDS_OVER) {
        JobClass::Batch
    } else {
        JobClass::Interactive
    }
}

/// What one job asks of a share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareAsk {
    pub cpu_millis: Option<u64>,
    pub mem_bytes: Option<u64>,
    pub max_secs: u64,
    pub exclusive: bool,
    pub class: JobClass,
}

/// The submit-time check against this server's mirrored share (§7
/// "Refused outright"; the node checks again at assign). `Err((code,
/// message))`. A class above the share's `top_class` (not `gate`) is
/// lowered, never refused: see [`clamp_class`].
pub fn share_refusal(l: &ShareLimits, a: &ShareAsk) -> Option<(&'static str, String)> {
    if a.class == JobClass::Gate && !l.allows_class(JobClass::Gate) {
        return Some((share::codes::GATE_NOT_ALLOWED, "this server's share on the node doesn't allow gate jobs".into()));
    }
    if a.exclusive && !l.exclusive {
        return Some((share::codes::EXCLUSIVE_NOT_ALLOWED, "this server's share on the node doesn't allow exclusive jobs".into()));
    }
    if a.max_secs > l.max_job_secs {
        return Some((
            share::codes::EXCEEDS_SHARE_CAPS,
            format!("--timeout {} is over this server's share of {} per job", human_secs(a.max_secs), human_secs(l.max_job_secs)),
        ));
    }
    if let Some(c) = a.cpu_millis.filter(|c| *c > u64::from(l.max_cpus) * 1000) {
        return Some((
            share::codes::EXCEEDS_SHARE_CAPS,
            format!("--cpus {} is over this server's share of {} CPUs per job", c as f64 / 1000.0, l.max_cpus),
        ));
    }
    if let Some(m) = a.mem_bytes.filter(|m| *m > u64::from(l.max_mem_gb) << 30) {
        return Some((
            share::codes::EXCEEDS_SHARE_CAPS,
            format!("--mem {:.1}G is over this server's share of {} GB per job", m as f64 / (1u64 << 30) as f64, l.max_mem_gb),
        ));
    }
    None
}

/// A class the share doesn't reach is lowered to its top class (a batch
/// share runs interactive asks as batch). `gate` is refused instead
/// ([`share_refusal`]).
pub fn clamp_class(l: &ShareLimits, class: JobClass) -> JobClass {
    if class == JobClass::Gate || l.allows_class(class) {
        class
    } else {
        l.top_class.min(JobClass::Interactive)
    }
}

/// The node's quote for this exact ask (`None` = no quote yet: the node
/// quotes a tenant's last four distinct asks). A missing size is 0.
pub fn quote_for(v: &ShareView, cpu_millis: Option<u64>, mem_bytes: Option<u64>) -> Option<&Quote> {
    let (c, m) = (cpu_millis.unwrap_or(0), mem_bytes.unwrap_or(0));
    v.quotes.iter().find(|q| q.cpu_millis == c && q.mem_bytes == m)
}

/// Can a job of this size start now on a shared node? The quote when the
/// node sent one; else this server's own count against its share (a
/// running slot free, nothing of ours queued there).
pub fn starts_now(v: &ShareView, cpu_millis: Option<u64>, mem_bytes: Option<u64>) -> bool {
    if v.state != ServerStatus::Active {
        return false;
    }
    match quote_for(v, cpu_millis, mem_bytes) {
        Some(q) => q.starts_now,
        None => v.running < v.limits.max_running && v.queued == 0,
    }
}

/// The ETA (seconds) a shared node quotes for this ask; `None` = unknown
/// (no quote, or blocked).
pub fn eta_for(v: &ShareView, cpu_millis: Option<u64>, mem_bytes: Option<u64>) -> Option<u64> {
    let q = quote_for(v, cpu_millis, mem_bytes)?;
    if q.starts_now {
        Some(0)
    } else {
        q.eta_secs
    }
}

/// Room this server has in the node's queue for more jobs: its share's
/// running + queued limits minus what it already has there (§6 step 4:
/// a full tenant queue keeps jobs waiting on the server, never fails them).
pub fn room(v: &ShareView, on_node: u32) -> u32 {
    (v.limits.max_running + v.limits.max_queued).saturating_sub(on_node)
}

/// How long after its last withdraw the mover waits before it may ask
/// again: `bounces` is the job's withdraws since its last move (the
/// `withdraws` column; a move resets it). 0 with no withdraw yet.
pub fn withdraw_gap(bounces: i64, withdrawn_at: Option<i64>) -> i64 {
    match (withdrawn_at, bounces) {
        (None, _) => 0,
        (Some(_), b) if b <= 0 => MOVE_GAP_SECS,
        (Some(_), b) => BOUNCE_BASE_SECS.saturating_mul(1i64 << (b - 1).min(16)).min(BOUNCE_MAX_SECS),
    }
}

/// Seconds until the mover may withdraw this job again (0 = now).
pub fn withdraw_wait(bounces: i64, withdrawn_at: Option<i64>, now: i64) -> i64 {
    withdrawn_at.map_or(0, |t| (t + withdraw_gap(bounces, withdrawn_at) - now).max(0))
}

/// May the mover withdraw this job now ([`withdraw_wait`] is 0).
pub fn may_withdraw(bounces: i64, withdrawn_at: Option<i64>, now: i64) -> bool {
    withdraw_wait(bounces, withdrawn_at, now) == 0
}

/// 7200 → "2h", 5400 → "90m", 45 → "45s".
pub fn human_secs(s: u64) -> String {
    if s >= 3600 && s % 3600 == 0 {
        format!("{}h", s / 3600)
    } else if s >= 60 && s % 60 == 0 {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

/// How long a share lasts, for a card (F5, prd-compute-share-by-assign-v1
/// §11.1): `Some(0)` → ", with no end date"; `Some(n)` → " for 7 days" (whole
/// days, else [`human_secs`]); `None` → the node's default: " for 7 days"
/// for someone else's server, ", with no end date" for one of yours.
pub fn for_words(for_secs: Option<i64>, team: bool) -> String {
    match for_secs {
        Some(n) if n > 0 => format!(" for {}", length_words(n as u64)),
        Some(_) => ", with no end date".into(),
        None if team => " for 7 days".into(),
        None => ", with no end date".into(),
    }
}

/// "7 days", "1 day", else [`human_secs`] ("12h").
pub fn length_words(secs: u64) -> String {
    match secs {
        86_400 => "1 day".into(),
        s if s > 0 && s % 86_400 == 0 => format!("{} days", s / 86_400),
        s => human_secs(s),
    }
}

/// "~6m", "~1h05m" (ETAs are durations, never clock times).
pub fn human_eta(secs: u64) -> String {
    if secs < 60 {
        "<1m".into()
    } else if secs < 3600 {
        format!("~{}m", secs.div_ceil(60))
    } else {
        format!("~{}h{:02}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// `running 1/1 · queued 2/10 · today 3.1 of 8 CPU-h · max 2h/job · 4 CPUs · 8 GB` (§4.2).
pub fn share_line(v: &ShareView) -> String {
    share_counts_line(v)
}

/// [`share_line`] for a node of a known OS (`nodes`, `info`), ending with
/// the share's network when it isn't full. `macos`: a Mac without
/// `no_lan_proxy` (its offer's `no-lan-proxy` feature) keeps `no-lan` as
/// `none` (Seatbelt can't tell the LAN from the internet), so it says so;
/// with it, `no-lan` jobs get the internet through a per-job proxy
/// (prd-compute-mac-no-lan-v1 §5.7).
pub fn share_line_on(v: &ShareView, macos: bool, no_lan_proxy: bool) -> String {
    let net = match v.limits.network {
        share::Network::On => "",
        share::Network::NoLan if macos && no_lan_proxy => " · network no-lan (internet through the node's proxy; HTTPS/TCP, no UDP)",
        share::Network::NoLan if macos => " · network none (the share says no-lan, which this Mac can't keep: no DNS, no downloads)",
        share::Network::NoLan => " · network no-lan (internet only)",
        share::Network::None => " · network none (no DNS, no downloads)",
    };
    format!("{}{net}", share_counts_line(v))
}

fn share_counts_line(v: &ShareView) -> String {
    let l = &v.limits;
    format!(
        "running {}/{} · queued {}/{} · today {:.1} of {} CPU-h · max {}/job · {} CPUs · {} GB{}",
        v.running,
        l.max_running,
        v.queued,
        l.max_queued,
        v.cpu_secs_today as f64 / 3600.0,
        l.cpu_hours_day,
        human_secs(l.max_job_secs),
        l.max_cpus,
        l.max_mem_gb,
        v.disk_used_bytes.map(|u| format!(" · disk {:.1} of {} GB", u as f64 / (1u64 << 30) as f64, l.disk_gb)).unwrap_or_default()
    )
}

/// What a blocked-by code means, for `get` and `queue` (§4.2).
pub fn blocked_words(code: &str) -> String {
    match code {
        share::blocked::FOREIGN_LOCK => concat!("the node is busy with work outside ", product_name!(), " (a lock file)").into(),
        share::blocked::PAUSED => "the node is paused".into(),
        share::blocked::SHARE_PAUSED => "the node's owner paused this server's share".into(),
        share::blocked::DISK_LOW => "the node is low on disk".into(),
        share::blocked::SERVER_OFFLINE => "a server is offline".into(),
        share::blocked::OVER_QUOTA => "this server is over its CPU-hours for today; it runs after the others".into(),
        share::blocked::INSTALLING_TOOLS => "the node is installing a toolchain".into(),
        share::codes::TENANT_DISK_FULL => "this server's disk budget on the node is full".into(),
        share::codes::TENANT_WALL_MISSING => "the node's wall for this server is missing (its owner is told)".into(),
        share::codes::FAIR_SHARE_WAIT => "fair share: another server's jobs run first".into(),
        share::codes::TENANT_QUEUE_FULL => "this server's queue on the node is full".into(),
        // prd-compute-job-tiers-v2 L6 (T25): why a job in a node's queue
        // doesn't start now. [`wait_words`] adds the numbers when known.
        share::blocked::WORKSPACE_RUNNING_FULL => "your workspace runs as many jobs here as its grant allows".into(),
        share::blocked::SERVER_RUNNING_FULL => "this server runs as many jobs here as its share allows".into(),
        share::blocked::SUBMITTER_RUNNING_FULL => "you run as many jobs here as the per-submitter cap allows".into(),
        share::blocked::WAITING_FOR_ROOM => "waiting for room on the node (slots, CPU or memory)".into(),
        share::blocked::WAITING_FOR_IDLE => "an exclusive job waits for the node to empty (or one is running)".into(),
        share::blocked::TIER_HOLD => "a CI or Priority job ahead takes the next free slot".into(),
        share::blocked::BACKFILL_HOLD => "a job ahead has waited 20+ min for room; nothing else starts until it fits".into(),
        share::blocked::TURN => "other submitters' jobs go first (turns)".into(),
        share::blocked::BATCH_WINDOW => BATCH_WAIT.into(),
        share::blocked::LINGERING => "a leftover process from an earlier job holds a slot".into(),
        crate::compute::proto::secret::codes::ISOLATION_WAIT => "a job with vault secrets can't share the node's job user with another workspace's job".into(),
        crate::compute::attempts::next::RETRY_COLD => "retried once on a clean slot (--cold-slot): waiting for the next placement pass".into(),
        other => other.replace('_', " "),
    }
}

/// Why a Batch job waits: it starts only on an idle node (agents read
/// "batch" as "cheap"; it means idle time).
pub const BATCH_WAIT: &str = "batch: waits for an idle node (it starts only when nothing else runs or waits there, one at a time)";

/// The one note a `--tier batch` submit prints.
pub const BATCH_SUBMIT_NOTE: &str = "batch waits for an idle node; use --tier standard for checks";

/// [`BATCH_WAIT`] with the node's running jobs: "batch: waits for an idle
/// node (1 other job running)".
pub fn batch_wait_words(running: Option<u32>) -> String {
    match running {
        Some(n) if n > 0 => format!("batch: waits for an idle node ({n} other job{} running)", if n == 1 { "" } else { "s" }),
        _ => BATCH_WAIT.to_string(),
    }
}

/// What the server knows when it words a wait (all optional: a missing
/// number just isn't printed).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WaitFacts {
    /// The job's own ask (`--cpus` in millicores, `--mem` in bytes).
    pub asks_cpu_millis: Option<u64>,
    pub asks_mem_bytes: Option<u64>,
    /// Free under the node's caps right now, and the caps.
    pub free_cpu_millis: Option<u64>,
    pub free_mem_bytes: Option<u64>,
    pub cap_cpu_millis: Option<u64>,
    pub cap_mem_bytes: Option<u64>,
    /// Running on the node, and its parallel slots.
    pub running: Option<u32>,
    pub parallel: Option<u32>,
    /// This workspace's running jobs here, and its grant's cap.
    pub ws_running: Option<u32>,
    pub ws_cap: Option<u32>,
    /// This server's running jobs here, and its share's `max_running`.
    pub server_running: Option<u32>,
    pub server_cap: Option<u32>,
    /// The submitter's running jobs here, and the per-submitter cap.
    pub submitter_running: Option<u32>,
    pub submitter_cap: Option<u32>,
    /// CE-8: CPU the OS sees idle (the node's caps minus its 1-minute load,
    /// from the last health frame). Reserved CPU isn't busy CPU: three
    /// jobs without `--cpus` can reserve all of it while the load is ~1.
    pub idle_cpu_millis: Option<u64>,
}

fn gb1(b: u64) -> String {
    let g = b as f64 / (1u64 << 30) as f64;
    let s = format!("{g:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s) + " GB"
}

fn cpus1(m: u64) -> String {
    let c = m as f64 / 1000.0;
    let s = format!("{c:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s) + " CPUs"
}

/// [`blocked_words`] with the numbers (prd-compute-job-tiers-v2 L6):
/// "your workspace runs 3 of 3 here (its grant)", "asks 4 CPUs, 24 GB;
/// 4 CPUs, 4 GB of 52 GB free; 2 of 3 running".
pub fn wait_words(code: &str, f: &WaitFacts) -> String {
    let n_of = |a: Option<u32>, b: Option<u32>| a.zip(b);
    match code {
        share::blocked::WORKSPACE_RUNNING_FULL | crate::compute::scheduler::GRANT_PARALLEL_FULL => match n_of(f.ws_running, f.ws_cap) {
            Some((r, c)) => format!("your workspace runs {r} of {c} here (its grant)"),
            None => blocked_words(share::blocked::WORKSPACE_RUNNING_FULL),
        },
        share::blocked::SERVER_RUNNING_FULL => match n_of(f.server_running, f.server_cap) {
            Some((r, c)) => format!("this server runs {r} of {c} here (its share)"),
            None => blocked_words(code),
        },
        share::blocked::SUBMITTER_RUNNING_FULL => match n_of(f.submitter_running, f.submitter_cap) {
            Some((r, c)) => format!("you run {r} of {c} here (per-submitter cap)"),
            None => blocked_words(code),
        },
        share::blocked::WAITING_FOR_ROOM | crate::compute::proto::refusal::LOCAL_RESOURCE_LIMIT | crate::compute::proto::refusal::PARALLEL_FULL => room_words(f),
        share::blocked::BATCH_WINDOW => batch_wait_words(f.running),
        other => blocked_words(other),
    }
}

/// CE-8: why a job waits for room on a node, naming the real limit in the
/// node's own terms: its slots ("runs at most 3 jobs at once"), the CPU
/// a job without `--cpus` reserves (the cap ÷ slots, `k2-node`'s rule),
/// or memory. Idle CPU is shown beside unreserved CPU, so "8 idle, 0
/// unreserved" reads as what it is.
pub fn room_words(f: &WaitFacts) -> String {
    let mut parts = Vec::new();
    if let Some((r, p)) = f.running.zip(f.parallel).filter(|(r, p)| *p > 0 && r >= p) {
        parts.push(format!("the node runs at most {p} job{} at once (its policy); {r} {} running", if p == 1 { "" } else { "s" }, if r == 1 { "is" } else { "are" }));
    }
    // What this job holds once it starts: its --cpus, else the default share.
    let default_cpu = f.cap_cpu_millis.zip(f.parallel).filter(|(c, p)| *c > 0 && *p > 0).map(|(c, p)| c / p as u64);
    let wants_cpu = f.asks_cpu_millis.or(default_cpu);
    if let (Some(want), Some(free)) = (wants_cpu, f.free_cpu_millis) {
        if want > free {
            let of = |n: u64| match f.cap_cpu_millis {
                Some(c) => format!("{} of {}", cpun(n), cpus1(c)),
                None => cpus1(n),
            };
            parts.push(match (f.asks_cpu_millis, default_cpu) {
                (None, Some(d)) => {
                    let hint = if d > 1000 { format!("pass --cpus {} (or fewer) so more fit", (d / 2000).max(1)) } else { "pass a smaller --cpus so more fit".to_string() };
                    format!("jobs without --cpus reserve {} each and {} unreserved: {hint}", of(d), of(free))
                }
                _ => format!("asks {}; {} unreserved", cpus1(want), of(free)),
            });
        }
    }
    let default_mem = f.cap_mem_bytes.zip(f.parallel).filter(|(c, p)| *c > 0 && *p > 0).map(|(c, p)| c / p as u64);
    if let (Some(want), Some(free)) = (f.asks_mem_bytes.or(default_mem), f.free_mem_bytes) {
        if want > free {
            let of = f.cap_mem_bytes.map(|c| format!(" of {}", gb1(c))).unwrap_or_default();
            let what = if f.asks_mem_bytes.is_some() { format!("asks {}", gb1(want)) } else { format!("jobs without --mem reserve {}", gb1(want)) };
            parts.push(format!("{what}; {}{of} free", gb1(free)));
        }
    }
    if parts.is_empty() {
        // Nothing short by our numbers: say what we know.
        let free: Vec<String> = [f.free_cpu_millis.map(cpus1), f.free_mem_bytes.map(gb1)].into_iter().flatten().collect();
        if !free.is_empty() {
            parts.push(format!("{} free", free.join(", ")));
        }
        if let Some((r, p)) = f.running.zip(f.parallel) {
            parts.push(format!("{r} of {p} running"));
        }
    }
    if let Some(i) = f.idle_cpu_millis.filter(|i| f.free_cpu_millis.is_some_and(|free| *i > free)) {
        parts.push(format!("idle CPU ~{} (reserved isn't busy)", cpun(i)));
    }
    if parts.is_empty() {
        blocked_words(share::blocked::WAITING_FOR_ROOM)
    } else {
        format!("waiting for room: {}", parts.join("; "))
    }
}

/// CPUs from millicores, the number only ("4", "1.5").
fn cpun(m: u64) -> String {
    cpus1(m).trim_end_matches(" CPUs").to_string()
}

// ── a node's room for every server (`k2 compute nodes`) ──────────────

/// Under this much unreserved CPU a node counts as full.
pub const FULL_UNDER_CPU_MILLIS: u64 = 1000;
/// Under this much free memory a node counts as full.
pub const FULL_UNDER_MEM_BYTES: u64 = 1 << 30;

/// A node's room for every server's jobs, from its offer (which counts
/// them all) beside this server's own started jobs there. Counts and
/// totals only: another server's jobs are never named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeRoom {
    /// Jobs running on the node, every server's.
    pub running: u32,
    /// This server's started jobs there.
    pub this_server: u32,
    /// Other servers' jobs running there (a shared node only; 0 on a node
    /// this server alone uses).
    pub other_servers: u32,
    /// No typical job fits now: every slot runs a job, or under one CPU is
    /// unreserved, or under 1 GB of memory is free.
    pub full: bool,
}

impl NodeRoom {
    /// Whose jobs fill a full node: `other_servers` (only theirs),
    /// `this_server` (only ours), `servers` (both). `None`: not full.
    pub fn busy(&self) -> Option<&'static str> {
        if !self.full {
            None
        } else if self.other_servers > 0 && self.this_server == 0 {
            Some("other_servers")
        } else if self.other_servers > 0 {
            Some("servers")
        } else {
            Some("this_server")
        }
    }
}

/// [`NodeRoom`] of the node behind `offer`; `this_server` = this server's
/// started jobs there.
pub fn node_room(offer: &Offer, this_server: u32) -> NodeRoom {
    let slots_full = offer.parallel_max > 0 && offer.running >= offer.parallel_max;
    let cpu_full = offer.caps.cpu_millis > 0 && offer.free.cpu_millis < FULL_UNDER_CPU_MILLIS;
    let mem_full = offer.caps.mem_bytes > 0 && offer.free.mem_bytes < FULL_UNDER_MEM_BYTES;
    NodeRoom {
        running: offer.running,
        this_server,
        other_servers: if is_shared(offer) { offer.running.saturating_sub(this_server) } else { 0 },
        full: slots_full || cpu_full || mem_full,
    }
}

// ── the owner's mirror of a node's servers (0216) ────────────────────

/// One server on a node this server owns (`compute_node_servers`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerRow {
    pub slot: u8,
    pub label: String,
    /// The full fingerprint once enrolled, else the code's 16-hex prefix.
    pub fp: Option<String>,
    pub state: String,
    pub trust: String,
    pub limits: ShareLimits,
    /// Today's usage and counts as the node reports them (running, queued,
    /// cpu_secs_today, …), plus the pending SAS and a refusal code.
    pub usage: Option<Value>,
    pub expires_at: Option<i64>,
    pub added_at: Option<i64>,
    pub added_by: Option<String>,
}

/// Parse a `servers.list` answer: exactly the pinned
/// [`share::ServersList`] (nested `limits`, the runtime facts kept as
/// `usage`: `running`, `queued`, `cpu_secs_today`, `online`, and `sas` /
/// `refusal` when set). A list that doesn't parse, or a server with a slot
/// out of range or an odd label, is an error, never skipped: a broken list
/// isn't mirrored.
pub fn parse_servers_list(result: &Value) -> Result<(share::ServersList, Vec<ServerRow>), String> {
    let list: share::ServersList = serde_json::from_value(result.clone()).map_err(|e| format!("servers.list: {e}"))?;
    let mut out = Vec::new();
    for e in &list.servers {
        if !share::valid_slot(e.slot) {
            return Err(format!("servers.list: {} has slot {} (0–7)", e.label, e.slot));
        }
        if !share::valid_label(&e.label) {
            return Err(format!("servers.list: {:?} isn't a plain label", e.label));
        }
        let mut usage = serde_json::json!({"running": e.running, "queued": e.queued, "cpu_secs_today": e.cpu_secs_today, "online": e.online});
        if let Some(s) = &e.sas {
            usage["sas"] = s.clone().into();
        }
        if let Some(r) = &e.refusal {
            usage["refusal"] = r.clone().into();
        }
        // Job tiers (T7): does its Priority count on the node (0.46.5+)?
        if let Some(p) = e.priority {
            usage["priority"] = p.into();
        }
        out.push(ServerRow {
            slot: e.slot,
            label: e.label.clone(),
            fp: e.fp.clone().or_else(|| Some(e.fp_prefix.clone())),
            state: e.state.as_str().to_string(),
            trust: e.trust.as_str().to_string(),
            limits: e.limits.clone(),
            usage: Some(usage),
            expires_at: e.expires_at,
            added_at: Some(e.added_at),
            added_by: Some(e.added_by.clone()),
        });
    }
    Ok((list, out))
}

/// `CODE.FP` (`ABCDE-FGHJK.0123456789abcdef`, §4.1) → `(code_binding,
/// fp_prefix)`. The code itself never leaves this function: only its
/// binding goes to the node, and it is treated as a credential (V79).
pub fn split_add_code(code_fp: &str) -> Result<(String, String), String> {
    let e = super::proto::pairing::EnrollString::parse(code_fp)
        .ok_or(concat!("the code is CODE.FP (ABCDE-FGHJK.0123456789abcdef), as `", cli_name!(), " compute node add` printed it on the new server"))?;
    if !share::valid_fp_prefix(&e.controller_fp_prefix) {
        return Err("the part after the dot is the new server's 16-hex key prefix".into());
    }
    Ok((super::proto::pairing::code_binding(&e.code), e.controller_fp_prefix))
}

#[cfg(test)]
mod tests {
    // ── the mover's damper ──

    /// A Batch job's wait says it waits for an idle node, with how many
    /// jobs run there now; never just a queue count.
    #[test]
    fn a_batch_wait_says_it_waits_for_an_idle_node() {
        let f = |running| WaitFacts { running, ..Default::default() };
        let code = super::share::blocked::BATCH_WINDOW;
        assert_eq!(wait_words(code, &f(Some(1))), "batch: waits for an idle node (1 other job running)");
        assert_eq!(wait_words(code, &f(Some(3))), "batch: waits for an idle node (3 other jobs running)");
        assert_eq!(wait_words(code, &f(None)), BATCH_WAIT);
        assert_eq!(wait_words(code, &f(Some(0))), BATCH_WAIT, "nothing running: another job is ready first");
        assert_eq!(blocked_words(code), BATCH_WAIT);
    }

    #[test]
    fn a_job_never_withdrawn_may_be_withdrawn_now() {
        assert!(may_withdraw(0, None, 1000));
        assert_eq!(withdraw_wait(0, None, 1000), 0);
    }

    #[test]
    fn after_a_move_the_next_withdraw_waits_only_the_short_gap() {
        // withdraws = 0 (a move reset it), withdrawn 10 s ago.
        assert_eq!(withdraw_wait(0, Some(990), 1000), MOVE_GAP_SECS - 10);
        assert!(!may_withdraw(0, Some(990), 1000));
        assert!(may_withdraw(0, Some(1000 - MOVE_GAP_SECS), 1000));
    }

    #[test]
    fn bounces_back_off_60_120_240_then_cap_at_300() {
        assert_eq!(withdraw_gap(1, Some(0)), 60);
        assert_eq!(withdraw_gap(2, Some(0)), 120);
        assert_eq!(withdraw_gap(3, Some(0)), 240);
        assert_eq!(withdraw_gap(4, Some(0)), 300);
        assert_eq!(withdraw_gap(40, Some(0)), 300);
    }

    #[test]
    fn there_is_no_lifetime_cap_on_withdraws() {
        // The old rule stopped at 2 withdraws for good; a job that bounced
        // five times may still try once its back-off passed.
        assert!(may_withdraw(5, Some(0), 300));
        assert!(!may_withdraw(5, Some(0), 299));
    }

    use super::*;
    use serde_json::json;
    use crate::compute::proto::share::Trust;

    #[test]
    fn room_words_name_the_slot_limit_and_the_default_reservation() {
        // CE-8 acceptance 1 (rig7-vps, 10-29): parallel 3, three jobs
        // without --cpus hold all 12 CPUs, load ~1 (idle ~8).
        let f = WaitFacts {
            free_cpu_millis: Some(0),
            free_mem_bytes: Some(28 << 30),
            cap_cpu_millis: Some(12_000),
            cap_mem_bytes: Some(52 << 30),
            running: Some(3),
            parallel: Some(3),
            idle_cpu_millis: Some(8_000),
            ..Default::default()
        };
        let w = wait_words(crate::compute::proto::refusal::PARALLEL_FULL, &f);
        assert_eq!(
            w,
            "waiting for room: the node runs at most 3 jobs at once (its policy); 3 are running; \
             jobs without --cpus reserve 4 of 12 CPUs each and 0 of 12 CPUs unreserved: pass --cpus 2 (or fewer) so more fit; \
             idle CPU ~8 (reserved isn't busy)"
        );
        // A job asking for its own CPUs, a free slot: the CPU, not the slots.
        let f = WaitFacts { asks_cpu_millis: Some(6_000), free_cpu_millis: Some(4_000), cap_cpu_millis: Some(12_000), running: Some(2), parallel: Some(3), ..Default::default() };
        assert_eq!(wait_words(share::blocked::WAITING_FOR_ROOM, &f), "waiting for room: asks 6 CPUs; 4 of 12 CPUs unreserved");
        // Memory.
        let f = WaitFacts { asks_mem_bytes: Some(24 << 30), free_mem_bytes: Some(8 << 30), cap_mem_bytes: Some(52 << 30), running: Some(1), parallel: Some(3), ..Default::default() };
        assert_eq!(wait_words(share::blocked::WAITING_FOR_ROOM, &f), "waiting for room: asks 24 GB; 8 GB of 52 GB free");
        // Nothing known: the plain words.
        assert_eq!(wait_words(share::blocked::WAITING_FOR_ROOM, &WaitFacts::default()), blocked_words(share::blocked::WAITING_FOR_ROOM));
    }

    fn limits() -> ShareLimits {
        ShareLimits::new_server(Trust::Team, false)
    }

    fn view(quotes: Vec<Quote>, running: u32, queued: u32) -> ShareView {
        ShareView {
            role: Role::Tenant,
            slot: 1,
            shared: true,
            servers: 2,
            owner_label: Some("rosita.k2.dev".into()),
            state: ServerStatus::Active,
            limits: limits(),
            running,
            queued,
            cpu_secs_today: 3 * 3600 + 360,
            expires_in_secs: Some(86_400),
            skew_secs: None,
            disk_used_bytes: None,
            quotes,
            priority: None,
        }
    }

    /// MT36: the share view's role first; with none, owner-only features
    /// say owner; a bare 0.46.2-style offer says nothing.
    #[test]
    fn the_offer_says_the_role() {
        use crate::compute::proto::frames::{Availability, Caps, Control, Free};
        let mut o = Offer {
            share: None,
            revision: 1,
            control: Control::Active,
            control_by: None,
            control_at: None,
            availability: Availability { ok: true, reasons: vec![] },
            caps: Caps { cpu_millis: 1000, mem_bytes: 1 << 30, disk_budget_bytes: 1 << 30, hard: true, gpus: 0 },
            free: Free { cpu_millis: 1000, mem_bytes: 1 << 30, disk_free_bytes: 1 << 30, gpus: 0 },
            slots: vec![],
            running: 0,
            parallel_max: 1,
            refusal: None,
            labels: Default::default(),
            tools: Default::default(),
            protocol: crate::compute::proto::PROTOCOL,
            boot_id: "b".into(),
            ledger_id: "l".into(),
            node_version: "0.46.4".into(),
            features: vec![share::FEATURE_SERVERS.into()], host: None, pkg: None, sim: None,
        };
        assert_eq!(offer_role(&o), None, "nothing to go on: keep the stored role");
        o.features.push(crate::compute::proto::admin::FEATURE_ADMIN.into());
        assert_eq!(offer_role(&o), Some(Role::Owner), "only the owner's session gets admin (V52)");
        o.share = Some(view(vec![], 0, 0));
        assert_eq!(offer_role(&o), Some(Role::Tenant), "the share view wins");
    }

    /// A shared node whose CPUs other servers' jobs reserve is full, and
    /// says whose jobs fill it, though this server runs nothing there (its
    /// share reads "running 0/3"). Counts only.
    #[test]
    fn node_room_says_a_node_is_full_of_other_servers_jobs() {
        use crate::compute::proto::frames::{Availability, Caps, Control, Free};
        let mut o = Offer {
            share: Some(view(vec![], 0, 0)),
            revision: 1,
            control: Control::Active,
            control_by: None,
            control_at: None,
            availability: Availability { ok: true, reasons: vec![] },
            caps: Caps { cpu_millis: 12_000, mem_bytes: 52 << 30, disk_budget_bytes: 1 << 40, hard: true, gpus: 0 },
            free: Free { cpu_millis: 0, mem_bytes: 20 << 30, disk_free_bytes: 1 << 40, gpus: 0 },
            slots: vec![],
            running: 3,
            parallel_max: 4,
            refusal: None,
            labels: Default::default(),
            tools: Default::default(),
            protocol: crate::compute::proto::PROTOCOL,
            boot_id: "b".into(),
            ledger_id: "l".into(),
            node_version: "0.46.12".into(),
            features: vec![share::FEATURE_QUEUE.into()],
            host: None,
            pkg: None,
            sim: None,
        };
        let r = node_room(&o, 0);
        assert_eq!(r, NodeRoom { running: 3, this_server: 0, other_servers: 3, full: true }, "no CPU unreserved, a slot still free");
        assert_eq!(r.busy(), Some("other_servers"));
        assert_eq!(node_room(&o, 1).busy(), Some("servers"), "both servers' jobs fill it");
        // Room again: not full, whoever runs there.
        o.free.cpu_millis = 2_400;
        assert_eq!(node_room(&o, 0).busy(), None);
        // Every slot runs a job: full.
        o.running = 4;
        assert!(node_room(&o, 0).full);
        // Little memory left: full.
        o.running = 1;
        o.free.mem_bytes = 512 << 20;
        assert_eq!(node_room(&o, 0).busy(), Some("other_servers"));
        // A node only this server uses: nobody else's jobs, whatever runs.
        o.share = None;
        o.features.clear();
        let r = node_room(&o, 0);
        assert_eq!((r.other_servers, r.busy()), (0, Some("this_server")));
    }

    #[test]
    fn class_comes_from_facts() {
        assert_eq!(class_for(false, false, None, false), JobClass::Interactive);
        assert_eq!(class_for(false, true, None, false), JobClass::Batch, "--detach is batch");
        assert_eq!(class_for(false, false, Some(4), false), JobClass::Interactive, "4 shards stay interactive");
        assert_eq!(class_for(false, false, Some(5), false), JobClass::Batch, "over 4 shards is batch");
        assert_eq!(class_for(false, false, None, true), JobClass::Batch, "soaks are batch");
        assert_eq!(class_for(true, true, None, false), JobClass::Gate, "--gate wins");
    }

    #[test]
    fn share_caps_refuse_at_submit() {
        let l = limits();
        let ok = ShareAsk { cpu_millis: Some(4000), mem_bytes: Some(8 << 30), max_secs: 7200, exclusive: false, class: JobClass::Interactive };
        assert_eq!(share_refusal(&l, &ok), None);
        let r = |a: ShareAsk| share_refusal(&l, &a).map(|(c, _)| c);
        assert_eq!(r(ShareAsk { max_secs: 7201, ..ok }), Some("exceeds_share_caps"));
        assert_eq!(r(ShareAsk { cpu_millis: Some(4001), ..ok }), Some("exceeds_share_caps"));
        assert_eq!(r(ShareAsk { mem_bytes: Some((8 << 30) + 1), ..ok }), Some("exceeds_share_caps"));
        assert_eq!(r(ShareAsk { exclusive: true, ..ok }), Some("exclusive_not_allowed"));
        assert_eq!(r(ShareAsk { class: JobClass::Gate, ..ok }), Some("gate_not_allowed"));
        let owner = ShareLimits::owner(2, 8, 16, 100, share::Network::On);
        assert_eq!(share_refusal(&owner, &ShareAsk { class: JobClass::Gate, exclusive: true, ..ok }), None);
        let batch_only = ShareLimits { top_class: JobClass::Batch, ..l.clone() };
        assert_eq!(clamp_class(&batch_only, JobClass::Interactive), JobClass::Batch);
        assert_eq!(clamp_class(&l, JobClass::Batch), JobClass::Batch);
    }

    #[test]
    fn quotes_say_starts_now_and_eta() {
        let q = |c, m, now, eta| Quote { cpu_millis: c, mem_bytes: m, starts_now: now, eta_secs: eta, eta_p90_secs: None, blocked_by: None };
        let v = view(vec![q(4000, 0, false, Some(360)), q(0, 0, true, None)], 1, 0);
        assert!(starts_now(&v, None, None), "the (0, 0) quote");
        assert!(!starts_now(&v, Some(4000), None));
        assert_eq!(eta_for(&v, Some(4000), None), Some(360));
        assert_eq!(eta_for(&v, None, None), Some(0));
        // No quote for this ask: our own count against the share.
        assert!(!starts_now(&v, Some(2000), None), "running 1/1");
        let free = view(vec![], 0, 0);
        assert!(starts_now(&free, Some(2000), None));
        assert_eq!(eta_for(&free, Some(2000), None), None);
        let mut paused = free.clone();
        paused.state = ServerStatus::Paused;
        assert!(!starts_now(&paused, None, None));
        assert_eq!(room(&v, 3), 8, "1 running + 10 queued − 3 on the node");
        assert_eq!(room(&v, 20), 0);
    }

    #[test]
    fn share_line_reads_like_the_prd() {
        assert_eq!(
            share_line(&view(vec![], 1, 2)),
            "running 1/1 · queued 2/10 · today 3.1 of 8 CPU-h · max 2h/job · 4 CPUs · 8 GB"
        );
        // 0.46.11: the disk share, when the node reports it.
        let mut with_disk = view(vec![], 1, 2);
        with_disk.disk_used_bytes = Some(38 << 30);
        with_disk.limits.disk_gb = 40;
        assert!(share_line(&with_disk).ends_with(" · disk 38.0 of 40 GB"), "{}", share_line(&with_disk));
        // A share without full network says so; a Mac keeps no-lan as none.
        let mut closed = view(vec![], 1, 2);
        closed.limits.network = share::Network::On;
        assert_eq!(share_line_on(&closed, true, true), share_line(&closed), "full network adds nothing");
        closed.limits.network = share::Network::NoLan;
        assert!(share_line_on(&closed, false, false).ends_with(" · network no-lan (internet only)"), "{}", share_line_on(&closed, false, false));
        assert!(share_line_on(&closed, false, true).ends_with(" · network no-lan (internet only)"), "Linux: the feature changes nothing");
        assert!(share_line_on(&closed, true, false).ends_with(" · network none (the share says no-lan, which this Mac can't keep: no DNS, no downloads)"));
        // prd-compute-mac-no-lan-v1 §5.7: a Mac with `no-lan-proxy`.
        assert!(share_line_on(&closed, true, true).ends_with(" · network no-lan (internet through the node's proxy; HTTPS/TCP, no UDP)"), "{}", share_line_on(&closed, true, true));
        closed.limits.network = share::Network::None;
        assert!(share_line_on(&closed, false, false).ends_with(" · network none (no DNS, no downloads)"));
        assert!(share_line_on(&closed, true, true).ends_with(" · network none (no DNS, no downloads)"), "none stays none on a Mac with the proxy");
        assert_eq!(human_eta(360), "~6m");
        assert_eq!(human_eta(3900), "~1h05m");
    }

    fn listing(slot: u8, label: &str, state: ServerStatus) -> share::ServerListing {
        share::ServerListing {
            slot,
            label: label.into(),
            state,
            trust: if slot == 0 { Trust::Own } else { Trust::Team },
            fp: (slot == 0).then(|| "ab".repeat(32)),
            fp_prefix: if slot == 0 { "ab".repeat(32) } else { "0123456789abcdef".into() },
            limits: if slot == 0 { ShareLimits::owner(2, 8, 16, 100, share::Network::On) } else { limits() },
            expires_at: (slot != 0).then_some(1_761_600_000),
            expires_in_secs: None,
            added_at: 1,
            added_by: "local:rosita".into(),
            running: 1,
            queued: 2,
            cpu_secs_today: 30,
            sas: (state == ServerStatus::Pending).then(|| "482913".to_string()),
            refusal: (state == ServerStatus::Refused).then(|| "server_too_old".to_string()),
            online: slot == 0,
            priority: None,
        }
    }

    /// F5 (U7): the four `for` cases on a card; never "for 0s".
    #[test]
    fn share_length_words() {
        assert_eq!(for_words(Some(0), true), ", with no end date");
        assert_eq!(for_words(Some(7 * 86_400), false), " for 7 days");
        assert_eq!(for_words(Some(86_400), true), " for 1 day");
        assert_eq!(for_words(Some(12 * 3600), true), " for 12h");
        assert_eq!(for_words(None, true), " for 7 days", "the node's default for someone else's server");
        assert_eq!(for_words(None, false), ", with no end date", "your own server: no end date");
        let card = super::super::admin::summarize("mini-2", "servers.add", &serde_json::json!({"url": "https://x.k2.dev", "trust": "team", "for_secs": 0}));
        assert!(card.contains("with no end date") && !card.contains("0s"), "{card}");
    }

    /// The pinned `servers.list` shape (share::ServersList), parsed
    /// exactly; anything else fails loudly.
    #[test]
    fn servers_list_parses_the_pinned_shape_and_fails_loudly() {
        let list = share::ServersList {
            max_servers: 3,
            cap: Some(3),
            solo: false,
            servers: vec![listing(0, "rosita.k2.dev", ServerStatus::Active), listing(1, "bixby.k2.dev", ServerStatus::Pending), listing(2, "old.k2.dev", ServerStatus::Refused)],
        };
        let (meta, rows) = parse_servers_list(&serde_json::to_value(&list).unwrap()).expect("parses");
        assert_eq!((meta.max_servers, meta.solo), (3, false));
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].slot, rows[0].trust.as_str(), rows[0].limits.weight), (0, "own", 1));
        assert_eq!(rows[0].fp.as_deref(), Some("ab".repeat(32).as_str()));
        assert_eq!(rows[1].fp.as_deref(), Some("0123456789abcdef"), "the code's prefix until it enrols");
        let u = rows[1].usage.as_ref().unwrap();
        assert_eq!((u["sas"].as_str(), u["queued"].as_u64(), u["online"].as_bool()), (Some("482913"), Some(2), Some(false)));
        assert_eq!(rows[1].expires_at, Some(1_761_600_000));
        assert_eq!((rows[2].state.as_str(), rows[2].usage.as_ref().unwrap()["refusal"].as_str()), ("refused", Some("server_too_old")));
        let mut bad = serde_json::to_value(&list).unwrap();
        bad["servers"][1]["slot"] = json!(9);
        assert!(parse_servers_list(&bad).is_err(), "slot out of range");
        let mut bad = serde_json::to_value(&list).unwrap();
        bad["servers"][1]["state"] = json!("weird");
        assert!(parse_servers_list(&bad).is_err());
        let mut bad = serde_json::to_value(&list).unwrap();
        bad["servers"][1]["label"] = json!("no spaces allowed");
        assert!(parse_servers_list(&bad).is_err());
        assert!(parse_servers_list(&json!({"servers": []})).is_err(), "max_servers and solo are required");
    }

    #[test]
    fn add_codes_split_into_binding_and_prefix() {
        let (b, fp) = split_add_code("ABCDE-FGHJK.0123456789ABCDEF").expect("splits");
        assert_eq!(fp, "0123456789abcdef");
        assert_eq!(b, super::super::proto::pairing::code_binding("ABCDEFGHJK"), "the binding of the normalized code");
        assert!(!b.contains("ABCDE"), "only the binding travels");
        assert!(split_add_code("ABCDE-FGHJK").is_err());
        assert!(split_add_code("ABCDE-FGHJK.0123").is_err());
    }

    /// prd-compute-job-tiers-v1 T7, T9, T12: what the server reads off a
    /// node's offer for tiers. No share = this server owns the node.
    #[test]
    fn tiers_ci_and_priority_from_the_offer() {
        use crate::compute::proto::frames::{Availability, Caps, Control, Free};
        let mut o = Offer {
            share: None,
            revision: 1,
            control: Control::Active,
            control_by: None,
            control_at: None,
            availability: Availability { ok: true, reasons: vec![] },
            caps: Caps { cpu_millis: 1000, mem_bytes: 1 << 30, disk_budget_bytes: 1 << 30, hard: true, gpus: 0 },
            free: Free { cpu_millis: 1000, mem_bytes: 1 << 30, disk_free_bytes: 1 << 30, gpus: 0 },
            slots: vec![],
            running: 0,
            parallel_max: 1,
            refusal: None,
            labels: Default::default(),
            tools: Default::default(),
            protocol: crate::compute::proto::PROTOCOL,
            boot_id: "b".into(),
            ledger_id: "l".into(),
            node_version: "0.46.5".into(),
            features: vec![], host: None, pkg: None, sim: None,
        };
        assert!(!tiers_on(&o));
        assert!(share_allows_ci(Some(&o)) && share_allows_ci(None), "a solo node (or none yet): the owner may send CI");
        assert_eq!(priority_counts(Some(&o)), Some(true));
        o.features.push(crate::compute::proto::tiers::FEATURE_TIERS.into());
        assert!(tiers_on(&o));
        // A guest share: no gate, Priority not counted unless the node says so.
        o.share = Some(view(vec![], 0, 0));
        assert!(!share_allows_ci(Some(&o)), "a guest share without gate never sends CI");
        assert_eq!(priority_counts(Some(&o)), None, "a node older than 0.46.5 says nothing");
        o.share.as_mut().unwrap().priority = Some(false);
        assert_eq!(priority_counts(Some(&o)), Some(false));
        o.share.as_mut().unwrap().priority = Some(true);
        assert_eq!(priority_counts(Some(&o)), Some(true));
        // gate needs top_class = gate too (T9).
        o.share.as_mut().unwrap().limits.gate = true;
        assert!(!share_allows_ci(Some(&o)), "gate without top_class gate is not CI");
        o.share.as_mut().unwrap().limits.top_class = JobClass::Gate;
        assert!(share_allows_ci(Some(&o)));
    }
}
