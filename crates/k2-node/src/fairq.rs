//! The node queue at run time (prd-compute-shared-queue-v1 §7, §12): the
//! start loop, usage accounting, positions and ETAs pushed to each server,
//! quotes and queue views. The rules themselves are pure
//! ([`k2_node_proto::queue`]); the queued jobs are rows in each tenant's
//! ledger (state `queued`), so they survive restarts (V47).
//!
//! Inputs other lanes feed (all idempotent, call on every change):
//! - [`FairQ::set_share`]: each server's share and status, from
//!   `servers.toml` and time (S1). Two or more `active` shares = shared mode.
//!   The owner without a line gets its default (policy-sized) share.
//! - [`FairQ::set_protocol`]: the protocol each server's session said in
//!   `Challenge.protocol` (S1). Below 3 = an old server that never queues.
//! - [`FairQ::set_blocked`]: a tenant-wide wait (`tenant_disk_full`,
//!   `tenant_wall_missing`; S3).
//! - [`crate::node::Node::queue_attach`]: right after a server's session
//!   attached, with its `Welcome.resume` (S1, session.rs).
//!
//! Outputs: [`FairQ::quotes`] (S1: `ShareView.quotes`), [`FairQ::view`]
//! (S1: answer `queue_get`), `StateUpdate.queue` pushed here on change.
//!
//! Solo nodes have no queued rows: the loop only accounts usage.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use k2_node_proto::frames::{Assign, Frame, JobState, StateUpdate};
use k2_node_proto::queue::{self, Caps, Config, Decision, Queued, Rotation, Running, Viewer};
use k2_node_proto::share::{codes, Network, QueuePos, QueueView, Quote, ServerStatus, ShareLimits, Slot, OWNER_SLOT};
use k2_node_proto::tiers::Tier;
use tokio::sync::Notify;

use crate::ledger::Row;
use crate::node::tenant::{share_refusal, Gate};
use crate::node::{Node, Tenant};
use crate::paths::Layout;
use crate::queue_store::{day_of, QueueStore};

/// How often the loop runs without a kick.
pub const TICK: Duration = Duration::from_secs(5);
/// How often decayed usage is written down.
pub const PERSIST_SECS: i64 = 60;

/// One server's share as the queue needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareInfo {
    pub label: String,
    pub limits: ShareLimits,
    pub status: ServerStatus,
}

/// A running attempt's accounting.
#[derive(Debug, Clone)]
struct RunMeta {
    class: k2_node_proto::share::JobClass,
    /// The plan's tier (views only: a running job is never reordered).
    tier: Tier,
    ws: String,
    session: Option<String>,
    /// The plan's turn key (the submitter, else the session): the
    /// per-submitter cap counts by it (L3).
    submitter: Option<String>,
    cmd_hash: String,
    cpu: u64,
    mem: u64,
    exclusive: bool,
    /// Node clock at start (ETAs).
    started_at: i64,
    /// Monotonic start and last accounting: usage counts in milliseconds,
    /// so short jobs weigh what they ran.
    started: std::time::Instant,
    accounted: std::time::Instant,
    /// (p50, p90) run time when it started.
    est: Option<(u64, u64)>,
    /// It got vault secrets (secret-env SE26).
    secret: bool,
    /// How it shares its uid (C2).
    uid: k2_node_proto::queue::UidShare,
    /// GPUs it holds (0.46.11).
    gpus: u32,
}

type Key = (Slot, String, u32);

/// Everything the queue keeps, behind ONE mutex (the SQLite store too):
/// with a single lock there is no lock order to get wrong (an st/store
/// inversion deadlocked a quote against a tick before). Never call into
/// the node while holding it.
struct State {
    store: QueueStore,
    shares: BTreeMap<Slot, ShareInfo>,
    protocol: BTreeMap<Slot, u32>,
    /// Does each server's Priority count here (`queue.toml`)? Absent = the
    /// default: the owner yes, guests no (prd-compute-job-tiers-v1 T7).
    priority: BTreeMap<Slot, bool>,
    blocked: BTreeMap<Slot, String>,
    /// Queued attempts that may start in the session with this hub epoch.
    gates: HashMap<Key, u64>,
    runs: HashMap<Key, RunMeta>,
    /// Decayed usage (millicore-seconds) and when it was last decayed.
    usage: BTreeMap<Slot, (u64, i64)>,
    /// The last `QueuePos` sent per queued attempt, with its session epoch.
    sent: HashMap<Key, (u64, QueuePos)>,
    rotation: Rotation,
    last_persist: i64,
    /// Today's CPU per server not yet written down (millicore-seconds),
    /// by `(slot, day)`: flushed with the usage, so a tick does no disk
    /// write while jobs just run.
    day_cpu: BTreeMap<(Slot, String), u64>,
    /// Job units a previous k2-node left, maybe still stopping (review
    /// B-M2): each counts as a running secret job of an unknown workspace.
    lingering: std::collections::BTreeSet<(Slot, String)>,
}

pub struct FairQ {
    pub cfg: Config,
    st: Mutex<State>,
    /// Run the loop now (an assign, a job end, an attach).
    pub kick: Notify,
}

/// The command's key for run-time history (first 16 hex of its argv hash).
pub fn cmd_hash(argv: &[String]) -> String {
    k2_node_proto::frames::argv_sha256(argv)[..16].to_string()
}

/// One snapshot the rules run on.
struct Snapshot {
    now: i64,
    caps: Caps,
    tenants: Vec<queue::Tenant>,
    running: Vec<Running>,
    queued: Vec<Queued>,
    /// Per `queued` index: its tenant and ledger row.
    rows: Vec<(Arc<Tenant>, Row)>,
    rotation: Rotation,
    labels: BTreeMap<Slot, String>,
}

impl Snapshot {
    fn input<'a>(&'a self, cfg: &'a Config) -> queue::Input<'a> {
        queue::Input {
            now: self.now,
            cfg,
            caps: &self.caps,
            tenants: &self.tenants,
            running: &self.running,
            queued: &self.queued,
            rotation: &self.rotation,
        }
    }
}

impl FairQ {
    pub fn open(layout: &Layout) -> Result<Self, String> {
        let store = QueueStore::open(&layout.state().join("queue.sqlite"))?;
        Self::with_store(store)
    }

    fn with_store(store: QueueStore) -> Result<Self, String> {
        let st = State {
            usage: store.usage()?,
            rotation: store.rotation()?,
            store,
            shares: BTreeMap::new(),
            protocol: BTreeMap::new(),
            priority: BTreeMap::new(),
            blocked: BTreeMap::new(),
            gates: HashMap::new(),
            runs: HashMap::new(),
            sent: HashMap::new(),
            last_persist: 0,
            day_cpu: BTreeMap::new(),
            lingering: std::collections::BTreeSet::new(),
        };
        // macOS runs every slot's jobs as one uid (SE26 reads it).
        Ok(Self { cfg: Config { one_uid: cfg!(target_os = "macos"), ..Config::default() }, st: Mutex::new(st), kick: Notify::new() })
    }

    // ── inputs ──────────────────────────────────────────────────────

    pub fn set_share(&self, slot: Slot, share: Option<ShareInfo>) {
        let mut st = self.st.lock().unwrap();
        match share {
            Some(s) => {
                st.shares.insert(slot, s);
            }
            None => {
                st.shares.remove(&slot);
            }
        }
        drop(st);
        self.kick.notify_one();
    }

    pub fn set_protocol(&self, slot: Slot, protocol: Option<u32>) {
        let mut st = self.st.lock().unwrap();
        match protocol {
            Some(p) => {
                st.protocol.insert(slot, p);
            }
            None => {
                st.protocol.remove(&slot);
            }
        }
    }

    /// The protocol `slot`'s server said (0 = not known yet: treated as old).
    pub fn protocol(&self, slot: Slot) -> u32 {
        self.st.lock().unwrap().protocol.get(&slot).copied().unwrap_or(0)
    }

    /// Does `slot`'s Priority count here (from `queue.toml`, read by the
    /// servers loop)? Returns whether the answer changed (its offer's
    /// `ShareView.priority` then changes too).
    pub fn set_priority(&self, slot: Slot, on: bool) -> bool {
        let mut st = self.st.lock().unwrap();
        let before = st.priority.get(&slot).copied().unwrap_or(slot == OWNER_SLOT);
        st.priority.insert(slot, on);
        drop(st);
        if before != on {
            self.kick.notify_one();
        }
        before != on
    }

    /// Does `slot`'s Priority count here (default: the owner yes, guests no)?
    pub fn priority(&self, slot: Slot) -> bool {
        self.st.lock().unwrap().priority.get(&slot).copied().unwrap_or(slot == OWNER_SLOT)
    }

    pub fn set_blocked(&self, slot: Slot, why: Option<String>) {
        let mut st = self.st.lock().unwrap();
        match why {
            Some(w) => {
                st.blocked.insert(slot, w);
            }
            None => {
                st.blocked.remove(&slot);
            }
        }
        drop(st);
        self.kick.notify_one();
    }

    /// Shared mode: two or more servers active on this node.
    pub fn shared(&self, _now: i64) -> bool {
        self.st.lock().unwrap().shares.values().filter(|s| s.status == ServerStatus::Active).count() >= 2
    }

    /// `slot`'s share; the owner without a `servers.toml` line gets one
    /// sized by the node's policy (it adds no cap the owner didn't have).
    pub fn share(&self, slot: Slot, node: &Node) -> Option<ShareInfo> {
        if let Some(s) = self.st.lock().unwrap().shares.get(&slot) {
            return Some(s.clone());
        }
        (slot == OWNER_SLOT).then(|| owner_default(node))
    }

    // ── bookkeeping from the node ───────────────────────────────────

    /// A job entered the queue in the session with hub `epoch`.
    pub(crate) fn queued(&self, slot: Slot, a: &Assign, epoch: u64, now: i64) {
        let key = (slot, a.fence.job_id.clone(), a.fence.generation);
        let mut st = self.st.lock().unwrap();
        st.gates.insert(key, epoch);
        // Keyed by the plan's own limits, absent = 0 (what the server
        // matches its plans with); quoted as an even share.
        let cpu = a.plan.limits.cpu_millis.unwrap_or(0);
        let mem = a.plan.limits.mem_bytes.unwrap_or(0);
        if let Err(e) = st.store.add_ask(slot, cpu, mem, now) {
            crate::nlog!("queue store: {e}");
        }
    }

    /// May start in the session with hub `epoch` (it listed the job).
    pub(crate) fn gate(&self, slot: Slot, job_id: &str, generation: u32, epoch: u64) {
        self.st.lock().unwrap().gates.insert((slot, job_id.to_string(), generation), epoch);
    }

    pub(crate) fn forget(&self, slot: Slot, job_id: &str, generation: u32) {
        let key = (slot, job_id.to_string(), generation);
        let mut st = self.st.lock().unwrap();
        st.gates.remove(&key);
        st.sent.remove(&key);
    }

    /// Send `slot`'s positions again (a new session).
    pub(crate) fn resend(&self, slot: Slot) {
        self.st.lock().unwrap().sent.retain(|k, _| k.0 != slot);
    }

    /// An attempt started (any path): account it from now.
    /// `gpu_mem`: what its GPU memory adds to its memory here (GPU jobs
    /// S6, [`crate::node::Node::gpu_mem_counted`]).
    pub(crate) fn started(&self, slot: Slot, a: &Assign, now: i64, caps: &Caps, uid: k2_node_proto::queue::UidShare, gpu_mem: u64) {
        let hash = cmd_hash(&a.plan.argv);
        let mut st = self.st.lock().unwrap();
        let hist = st.store.duration(slot, &hash).ok().flatten();
        let est = hist.or_else(|| a.plan.est_secs.map(|p| (p, a.plan.est_p90_secs.unwrap_or(p))));
        let meta = RunMeta {
            class: a.plan.class.unwrap_or_default(),
            tier: a.plan.tier_or_class(),
            ws: a.plan.workspace_id.clone(),
            session: a.plan.session_id.clone(),
            submitter: a.plan.turn_key(),
            cmd_hash: hash,
            cpu: a.plan.limits.cpu_millis.unwrap_or_else(|| caps.default_cpu()),
            mem: a.plan.limits.mem_bytes.unwrap_or_else(|| caps.default_mem()).saturating_add(gpu_mem),
            exclusive: a.plan.exclusive,
            started_at: now,
            started: std::time::Instant::now(),
            accounted: std::time::Instant::now(),
            est,
            secret: !a.plan.secret_env.is_empty(),
            uid,
            gpus: a.plan.gpu.map_or(0, |g| g.count),
        };
        let key = (slot, a.fence.job_id.clone(), a.fence.generation);
        st.gates.remove(&key);
        st.sent.remove(&key);
        st.runs.insert(key, meta);
    }

    /// A lingering unit appears (`on`) or is confirmed gone (review B-M2).
    pub(crate) fn set_lingering(&self, slot: Slot, unit: &str, on: bool) {
        let mut st = self.st.lock().unwrap();
        if on {
            st.lingering.insert((slot, unit.to_string()));
        } else {
            st.lingering.remove(&(slot, unit.to_string()));
        }
        drop(st);
        self.kick.notify_one();
    }

    /// Decayed usage of every server now (millicore-seconds).
    pub fn usage(&self, now: i64) -> BTreeMap<Slot, u64> {
        let st = self.st.lock().unwrap();
        st.usage.iter().map(|(s, (u, at))| (*s, queue::decay(*u, now - at, self.cfg.half_life_secs))).collect()
    }

    // ── the loop ────────────────────────────────────────────────────

    /// Account running jobs up to `now`: decayed usage, daily totals, and
    /// the run time of jobs that ended (ETAs).
    fn account(&self, node: &Node, now: i64) {
        let live: HashSet<Key> = node.running_snaps().into_iter().map(|r| (r.slot, r.job_id, r.generation)).collect();
        let day = day_of(now);
        let mut guard = self.st.lock().unwrap();
        let st = &mut *guard;
        let half = self.cfg.half_life_secs;
        let mut add = Vec::new();
        let mut ended = Vec::new();
        for (k, m) in st.runs.iter_mut() {
            let dt_ms = m.accounted.elapsed().as_millis() as u64;
            if dt_ms > 0 {
                add.push((k.0, m.cpu.saturating_mul(dt_ms) / 1000));
                m.accounted = std::time::Instant::now();
            }
            if !live.contains(k) {
                ended.push(k.clone());
            }
        }
        for (slot, used) in add {
            let (u, at) = st.usage.get(&slot).copied().unwrap_or((0, now));
            st.usage.insert(slot, (queue::decay(u, now - at, half).saturating_add(used), now));
            *st.day_cpu.entry((slot, day.clone())).or_default() += used;
        }
        for k in &ended {
            let m = st.runs.remove(k).expect("listed");
            let secs = (m.started.elapsed().as_millis() as u64).div_ceil(1000);
            if secs > 0 {
                let _ = st.store.add_duration(k.0, &m.cmd_hash, secs);
            }
            let _ = st.store.add_day(k.0, &day, 0, secs, 1);
        }
        if !ended.is_empty() || now - st.last_persist >= PERSIST_SECS {
            for (slot, (u, at)) in st.usage.clone() {
                let _ = st.store.set_usage(slot, u, at);
            }
            // Whole CPU-seconds go down; the remainder waits for the next flush.
            for ((slot, d), ms) in st.day_cpu.iter_mut() {
                if *ms >= 1000 && st.store.add_day(*slot, d, *ms / 1000, 0, 0).is_ok() {
                    *ms %= 1000;
                }
            }
            st.day_cpu.retain(|(_, d), ms| *ms > 0 && *d == day);
            st.last_persist = now;
        }
    }

    /// The rules' view of the node right now.
    fn snapshot(&self, node: &Node, now: i64) -> Snapshot {
        let caps = node.queue_caps();
        let tenants_all = node.tenants();
        let day = day_of(now);
        let shares: Vec<(Arc<Tenant>, ShareInfo)> = tenants_all.iter().filter_map(|t| self.share(t.slot, node).map(|s| (t.clone(), s))).collect();
        let guard = self.st.lock().unwrap();
        let st = &*guard;
        let store = &st.store;
        let tenants: Vec<queue::Tenant> = shares
            .iter()
            .filter(|(_, s)| matches!(s.status, ServerStatus::Active | ServerStatus::Paused))
            .map(|(t, s)| {
                let (u, at) = st.usage.get(&t.slot).copied().unwrap_or((0, now));
                // A paused share's jobs wait (they never start); else the
                // tenant's own hold, if any.
                let blocked = match share_refusal(s.status, Gate::Start) {
                    Some((code, _)) => Some(code.to_string()),
                    None => st.blocked.get(&t.slot).cloned(),
                };
                queue::Tenant {
                    slot: t.slot,
                    limits: s.limits.clone(),
                    usage: queue::decay(u, now - at, self.cfg.half_life_secs),
                    cpu_secs_today: store.day_cpu_secs(t.slot, &day).unwrap_or(0) + st.day_cpu.get(&(t.slot, day.clone())).copied().unwrap_or(0) / 1000,
                    blocked,
                    priority: st.priority.get(&t.slot).copied().unwrap_or(t.slot == OWNER_SLOT),
                }
            })
            .collect();
        let running: Vec<Running> = st
            .runs
            .iter()
            .map(|(k, m)| {
                let elapsed = (now - m.started_at).max(0) as u64;
                let left = |d: u64| d.saturating_sub(elapsed).max(30);
                Running {
                    slot: k.0,
                    job_id: k.1.clone(),
                    generation: k.2,
                    workspace_id: m.ws.clone(),
                    session_id: m.session.clone(),
                    class: m.class,
                    tier: m.tier,
                    cpu_millis: m.cpu,
                    mem_bytes: m.mem,
                    exclusive: m.exclusive,
                    left_p50: m.est.map(|e| left(e.0)),
                    left_p90: m.est.map(|e| left(e.1)),
                    secret: m.secret,
                    uid: m.uid,
                    submitter: m.submitter.clone(),
                    gpus: m.gpus,
                }
            })
            .chain(st.lingering.iter().map(|(slot, unit)| Running {
                slot: *slot,
                job_id: format!("{}{unit}", crate::node::LINGER_PREFIX),
                generation: 0,
                workspace_id: crate::node::LINGER_WORKSPACE.to_string(),
                session_id: None,
                class: k2_node_proto::share::JobClass::Batch,
                tier: Tier::Normal,
                cpu_millis: 0,
                mem_bytes: 0,
                exclusive: false,
                left_p50: None,
                left_p90: None,
                secret: true,
                uid: Default::default(),
                submitter: None,
                gpus: 0,
            }))
            .collect();
        let mut queued = Vec::new();
        let mut rows = Vec::new();
        for t in &tenants_all {
            let epoch = *t.hub.connected.borrow();
            for r in t.ledger.lock().unwrap().queued().unwrap_or_default() {
                let hash = cmd_hash(&r.plan.argv);
                let hist = store.duration(t.slot, &hash).ok().flatten();
                let gate = st.gates.get(&(t.slot, r.job_id.clone(), r.generation)).copied();
                queued.push(Queued {
                    slot: t.slot,
                    job_id: r.job_id.clone(),
                    generation: r.generation,
                    workspace_id: r.plan.workspace_id.clone(),
                    session_id: r.plan.session_id.clone(),
                    class: r.plan.class.unwrap_or_default(),
                    tier: r.plan.tier_or_class(),
                    cpu_millis: r.plan.limits.cpu_millis,
                    // GPU jobs S6: plus its GPU memory on a unified GPU.
                    mem_bytes: node.plan_mem(&r.plan),
                    exclusive: r.plan.exclusive,
                    enqueued_at: r.enqueued_at.unwrap_or(r.created_at),
                    arrival: r.seq as u64,
                    est_p50: hist.map(|h| h.0).or(r.plan.est_secs),
                    est_p90: hist.map(|h| h.1).or(r.plan.est_p90_secs).or(r.plan.est_secs),
                    ws_max_running: r.plan.ws_max_running,
                    eligible: epoch != 0 && gate == Some(epoch),
                    secret: !r.plan.secret_env.is_empty(),
                    uid: node.uid_share(t, &r.plan),
                    submitter: r.plan.turn_key(),
                    submitter_max_running: r.plan.submitter_max_running,
                    gpus: r.plan.gpu.map_or(0, |g| g.count),
                });
                rows.push((t.clone(), r));
            }
        }
        let labels = shares.iter().map(|(t, s)| (t.slot, s.label.clone())).collect();
        Snapshot { now, caps, tenants, running, queued, rows, rotation: st.rotation.clone(), labels }
    }

    /// One pass: account, end what time ended, start what the rules say,
    /// push positions that moved.
    pub fn tick(&self, node: &Arc<Node>) {
        let now = node.now();
        self.account(node, now);
        // Shares that ended by time or were revoked: their queued jobs end
        // (running ones finish).
        for t in node.tenants() {
            if let Some(s @ (ServerStatus::Expired | ServerStatus::Revoked)) = self.share(t.slot, node).map(|s| s.status) {
                if let Some((code, _)) = share_refusal(s, Gate::Start) {
                    node.queue_cancel_tenant(&t, code);
                }
            }
        }
        let snap = self.snapshot(node, now);
        if snap.queued.is_empty() {
            return;
        }
        let d: Decision = queue::decide(&snap.input(&self.cfg));
        let mut started = HashSet::new();
        for i in &d.start {
            let (t, r) = &snap.rows[*i];
            if node.start_queued(t, r) {
                started.insert(*i);
            }
        }
        {
            let mut st = self.st.lock().unwrap();
            st.rotation = d.rotation.clone();
            if let Err(e) = st.store.set_rotation(&d.rotation) {
                crate::nlog!("queue store: {e}");
            }
        }
        // Positions and ETAs for the jobs still waiting, sent on change.
        for (i, (t, r)) in snap.rows.iter().enumerate() {
            if started.contains(&i) || !snap.queued[i].eligible {
                continue;
            }
            let info = &d.info[i];
            let pos = QueuePos { pos: info.pos, of: Some(info.of), eta_secs: info.eta_secs, eta_p90_secs: info.eta_p90_secs, blocked_by: info.blocked_by.clone() };
            let epoch = *t.hub.connected.borrow();
            let key = (t.slot, r.job_id.clone(), r.generation);
            let mut st = self.st.lock().unwrap();
            if st.sent.get(&key) == Some(&(epoch, pos.clone())) {
                continue;
            }
            let f = Frame::State(StateUpdate {
                queue: Some(pos.clone()),
                job_id: r.job_id.clone(),
                generation: r.generation,
                state: JobState::Queued,
                reason: Some(codes::NODE_QUEUED.into()),
                detail: None,
                at: now,
                exit: None,
                src: None,
                log_seq: 0,
                outputs: None,
            });
            if t.hub.send(f) {
                st.sent.insert(key, (epoch, pos));
            }
        }
    }

    // ── outputs ─────────────────────────────────────────────────────

    /// `t`'s quotes: start-now or a rounded ETA for its last four distinct
    /// job sizes on this node (V53). Rides the 30 s offer.
    pub fn quotes(&self, node: &Node, t: &Tenant) -> Vec<Quote> {
        let now = node.now();
        // The lock is released before the snapshot takes it again.
        let asks = self.st.lock().unwrap().store.asks(t.slot).unwrap_or_default();
        if asks.is_empty() {
            return Vec::new();
        }
        let snap = self.snapshot(node, now);
        let input = snap.input(&self.cfg);
        asks.into_iter().map(|(cpu, mem)| queue::quote(&input, t.slot, cpu, mem)).collect()
    }

    /// The queue as `t`'s server may see it (`queue_get`).
    pub fn view(&self, node: &Node, t: &Tenant, request_id: &str) -> QueueView {
        let now = node.now();
        let snap = self.snapshot(node, now);
        let input = snap.input(&self.cfg);
        let d = queue::decide(&input);
        let mut v = queue::view(&input, &d, &Viewer { slot: t.slot, owner: t.is_owner(), labels: &snap.labels, tiers: t.speaks_tiers(), tiers2: t.speaks_tiers2() }, request_id);
        // A server whose share ended (revoked, expired, refused, or no
        // line) keeps its session only to hear its own jobs end: it sees
        // its own rows and nothing of anyone else's (review B8).
        let live = t.is_owner() || matches!(t.status_at(now), Some(ServerStatus::Active | ServerStatus::Paused | ServerStatus::Pending));
        if !live {
            v.entries.retain(|e| e.mine);
            for (i, e) in v.entries.iter_mut().enumerate() {
                e.pos = i as u32 + 1;
            }
            v.totals.clear();
        }
        v
    }
}

/// The owner's share when `servers.toml` has no line for it: sized by the
/// node's own policy, weight 1 like every server, gate allowed (§11.1).
fn owner_default(node: &Node) -> ShareInfo {
    let caps = node.queue_caps();
    let gb = (caps.mem_bytes >> 30).max(1) as u32;
    let cpus = caps.cpu_millis.div_ceil(1000).max(1) as u32;
    let network = Network::of_policy(&node.local.lock().unwrap().policy.network);
    ShareInfo {
        label: node.owner().pin.lock().unwrap().as_ref().map(|p| p.controller_label()).unwrap_or_default(),
        limits: ShareLimits::owner(caps.parallel_max.clamp(1, 64), cpus.min(1024), gb.min(4096), 100, network),
        status: ServerStatus::Active,
    }
}

/// The loop: every [`TICK`], and at once on a kick.
pub fn spawn(node: &Arc<Node>) {
    let node = node.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = node.fairq.kick.notified() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
            // SQLite and ledger reads: off the async workers.
            let n = node.clone();
            if let Err(e) = tokio::task::spawn_blocking(move || n.fairq.tick(&n)).await {
                crate::nlog!("queue tick: {e}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cmd_hash_is_the_argv_digest_prefix() {
        let a = vec!["cargo".to_string(), "test".to_string()];
        assert_eq!(cmd_hash(&a).len(), 16);
        assert_eq!(cmd_hash(&a), cmd_hash(&a.clone()));
        assert_ne!(cmd_hash(&a), cmd_hash(&["cargo".to_string()]));
    }

    #[test]
    fn shared_mode_needs_two_active_shares() {
        let q = FairQ::with_store(QueueStore::open_in_memory().unwrap()).unwrap();
        let s = |status| ShareInfo { label: "x".into(), limits: ShareLimits::new_server(k2_node_proto::share::Trust::Own, false), status };
        assert!(!q.shared(0));
        q.set_share(0, Some(s(ServerStatus::Active)));
        assert!(!q.shared(0), "one server is solo");
        q.set_share(1, Some(s(ServerStatus::Paused)));
        assert!(!q.shared(0), "a paused second server doesn't share yet");
        q.set_share(1, Some(s(ServerStatus::Active)));
        assert!(q.shared(0));
        q.set_share(1, None);
        assert!(!q.shared(0));
        assert_eq!(q.protocol(1), 0, "unknown protocol is old");
        q.set_protocol(1, Some(3));
        assert_eq!(q.protocol(1), 3);
    }

    /// T7: the owner's Priority counts by default, a guest's doesn't;
    /// `queue.toml` says otherwise per server, and a change is reported.
    #[test]
    fn priority_defaults_to_the_owner_only_and_reports_changes() {
        let q = FairQ::with_store(QueueStore::open_in_memory().unwrap()).unwrap();
        assert!(q.priority(OWNER_SLOT));
        assert!(!q.priority(1));
        assert!(!q.set_priority(OWNER_SLOT, true), "same as the default: no change");
        assert!(q.set_priority(1, true));
        assert!(q.priority(1));
        assert!(!q.set_priority(1, true));
        assert!(q.set_priority(OWNER_SLOT, false));
        assert!(!q.priority(OWNER_SLOT));
    }
}
