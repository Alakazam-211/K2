//! Jobs keep running through k2-node updates
//! (prd-compute-update-continuity-v1 §5.3–§5.7, U3).
//!
//! - **Run facts** ([`RunFacts`], the ledger's `run_json`): how a later
//!   k2-node process finds a running job again. Written as `provisional`
//!   before the spawn, then `unit` (Linux wall) or `holder` (macOS, test
//!   nodes) once it runs; the spool offsets move as the journal fills.
//! - **Detach** ([`Node::detach_for_update`]): on a K2-made restart whose
//!   mark says `keep` and names this very process (pid + start time, §5.4),
//!   every job with `unit`/`holder` facts is left running; anything else
//!   (a secret job, a job still preparing, an unwalled one) stops with
//!   `node_update` as before.
//! - **Adopt, two phases (C1).** Phase 1 is in `tenant::reconcile`: this
//!   boot's open rows with known facts are kept open (adoptable), a
//!   `provisional` row's process is stopped, the rest end as before.
//!   Phase 2 ([`Node::adopt_rows`]) runs once the `Node` exists and before
//!   anything else does (the queue, the disk guard, the session): each job
//!   goes back into the running map with its reservation, warm slot, job
//!   cache and smoke lock, its journal reopens, and `supervise` takes over.
//!   A job that ended while no node watched ends now with what its unit or
//!   holder says; a newer format than this build knows is stopped, never
//!   adopted (C10).
//! - **Tenant slots (C2).** At start, a slot whose server will open again
//!   adopts in `add_tenant`; a slot that won't (no line, a changed line, no
//!   pin) has its jobs stopped and released before anything of it is
//!   deleted. A slot that should open but doesn't within
//!   [`TENANT_ADOPT_WAIT`] is treated the same way.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use k2_node_proto::frames::{Assign, Fence, JobState, LogStream};
use k2_node_proto::share::{Slot, OWNER_SLOT};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::run::{kill_job_group, Live, OutSrc, Proc};
use super::{Node, RunningJob, StopReason, Tenant};
use crate::hold::HoldFacts;
use crate::journal::JournalWriter;
use crate::ledger::Row;
use crate::runner::JobDirs;
use crate::slots::Lease;
use crate::spool::SpoolFile;
use crate::wall::Wall;

/// The run facts' format. A row with a higher `v` (a rollback from a newer
/// k2-node) is stopped, never adopted (C10).
pub const RUN_V: u32 = 1;

/// The stop reason that means "leave it running for the next process"
/// (never a job state anyone sees).
pub const DETACH: &str = "__k2_node_detach";

/// How long a slot that should open again may take before its adopted
/// jobs are stopped instead (its server's line never came back).
pub const TENANT_ADOPT_WAIT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    /// Written before the spawn: whatever it names is stopped at the next
    /// start (C18).
    Provisional,
    Unit,
    Holder,
}

/// A warm slot lease, as the run facts keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeaseFacts {
    pub project_key: String,
    pub slot: Option<u32>,
    pub dir: PathBuf,
    pub warm: bool,
}

impl LeaseFacts {
    pub fn of(l: &Lease) -> Self {
        Self { project_key: l.project_key.clone(), slot: l.slot, dir: l.dir.clone(), warm: l.warmth == "warm" }
    }

    pub fn lease(&self) -> Lease {
        Lease { project_key: self.project_key.clone(), slot: self.slot, dir: self.dir.clone(), warmth: if self.warm { "warm" } else { "cold" } }
    }
}

/// A job cache hold, as the run facts keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldFacts {
    pub dir: PathBuf,
    pub ws_dir: PathBuf,
    pub name: String,
    pub uid: u32,
}

impl HeldFacts {
    pub fn of(h: &super::job_cache::Held) -> Self {
        Self { dir: h.dir.clone(), ws_dir: h.ws_dir.clone(), name: h.name.clone(), uid: h.uid }
    }
}

/// How a running job can be found again (ledger `run_json`, §5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFacts {
    pub v: u32,
    pub kind: RunKind,
    /// The k2-node that started it.
    pub node_version: String,
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub hold_dir: Option<PathBuf>,
    /// Copied once from the holder's `hold.json` (never re-read, C6).
    #[serde(default)]
    pub holder: Option<HoldFacts>,
    #[serde(default)]
    pub out: Option<SpoolFile>,
    #[serde(default)]
    pub err: Option<SpoolFile>,
    pub cwd: PathBuf,
    pub target: PathBuf,
    #[serde(default)]
    pub lease: Option<LeaseFacts>,
    pub mem_limit: u64,
    /// Unix seconds.
    pub deadline: i64,
    #[serde(default)]
    pub smoke: bool,
    #[serde(default)]
    pub port_block: Option<u16>,
    #[serde(default)]
    pub job_cache: Option<HeldFacts>,
    /// The server spoke the easy-mode protocol when it started (its log
    /// lines and outputs).
    #[serde(default)]
    pub easy: bool,
    #[serde(default)]
    pub tools_used: BTreeMap<String, String>,
    /// Output the journal dropped over the log cap so far.
    #[serde(default)]
    pub log_dropped: u64,
    /// The Rust channels it resolved (never moved under it).
    #[serde(default)]
    pub rust: Vec<String>,
    /// Protocol 9: receipt v2's start-time facts (a plan with
    /// `receipt_v: 2`), so the process that adopts the job signs what was
    /// true when it started. Absent otherwise (older rows read as none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci_run: Option<k2_node_proto::ci::RunFacts>,
    /// A Mac no-lan job's egress proxy (prd-compute-mac-no-lan-v1 §5.2):
    /// it outlives this k2-node like the job, and the next one tails its
    /// log on from `offset`. Absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub egress: Option<super::egress_run::EgressRun>,
    /// A unit job's `job-exec` rc file (`wall::EXEC_RC`): the shim records
    /// the command's exit there, so the process that adopts the job can
    /// prove it even after systemd forgot the unit. Absent for jobs
    /// started by 0.46.13 or older (their exit is what systemd still
    /// records, or unknown).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rc_file: Option<PathBuf>,
}

/// Phase 1's sort of this boot's open rows with run facts.
#[derive(Default)]
pub struct Sorted {
    pub adoptable: Vec<(Row, RunFacts)>,
    /// `provisional` rows, and rows whose facts this build can't read or
    /// use: ended as before; their process is stopped.
    pub stop: Vec<(Row, Option<RunFacts>)>,
}

/// Phase 1 (C1, C10): which open rows of this boot the new process adopts.
/// `unit` facts need the job wall; `holder` facts need nothing but files
/// and signals.
pub fn sort(rows: Vec<Row>, wall: &Wall) -> Sorted {
    let mut out = Sorted::default();
    for r in rows {
        let facts = r.run_json.as_deref().and_then(|j| serde_json::from_str::<RunFacts>(j).ok());
        let usable = match &facts {
            Some(f) if f.v > RUN_V => false,
            Some(f) if f.kind == RunKind::Unit => matches!(wall, Wall::JobUser { .. }) && f.unit.is_some(),
            Some(f) if f.kind == RunKind::Holder => f.holder.as_ref().is_some_and(|h| h.v <= crate::hold::HOLD_V) && f.hold_dir.is_some(),
            _ => false,
        };
        match facts {
            Some(f) if usable => out.adoptable.push((r, f)),
            f => out.stop.push((r, f)),
        }
    }
    out
}

/// Stop what a row's facts name, without adopting it: its holder (and the
/// job's group) or nothing more (a unit is released by the caller like
/// every interrupted row's).
pub fn stop_named(f: &RunFacts) {
    // Its egress proxy goes with it (it would end with the job's group or
    // at its deadline anyway).
    if let Some(e) = &f.egress {
        crate::egress::proc::terminate(&e.facts);
    }
    if let Some(h) = &f.holder {
        if crate::hold::alive(h.pid, h.start) {
            crate::hold::terminate(h.pid, h.start);
        }
        crate::hold::kill_job_group(h);
    } else if let Some(dir) = &f.hold_dir {
        // Provisional: the holder may have started and written its facts.
        if let Some(h) = crate::hold::read_small(dir, crate::hold::FACTS_FILE).and_then(|b| serde_json::from_slice::<HoldFacts>(&b).ok()) {
            if crate::hold::alive(h.pid, h.start) {
                crate::hold::terminate(h.pid, h.start);
            }
            crate::hold::kill_job_group(&h);
        }
    }
}

impl Node {
    /// Phase 2 (C1): put `rows` (sorted adoptable by `reconcile`) back in
    /// the running map and supervise them. Runs before the node's
    /// background loops and session, and for a tenant before it joins the
    /// tenant map, so no sweep ever sees an adoptable row as an orphan.
    pub(super) async fn adopt_rows(self: &Arc<Self>, t: &Arc<Tenant>, rows: Vec<(Row, RunFacts)>) {
        let mut keep: Vec<String> = Vec::new();
        let n = rows.len();
        for (row, f) in rows {
            keep.push(t.job_key(&row.job_id, row.generation));
            self.adopt_one(t, row, f).await;
        }
        if n > 0 {
            crate::nlog!("slot {}: adopted {n} running job(s) from the last k2-node", t.slot);
        }
        self.sweep_run_leftovers(t, &keep);
        self.write_status();
    }

    async fn adopt_one(self: &Arc<Self>, t: &Arc<Tenant>, row: Row, f: RunFacts) {
        let job = row.job_id.clone();
        let gen = row.generation;
        let key = t.job_key(&job, gen);
        let a = Assign { fence: Fence { job_id: job.clone(), attempt: row.attempt, generation: gen, plan_digest: row.plan_digest.clone() }, plan: row.plan.clone() };
        let dirs = JobDirs::new(t.paths.job_dir(&job, gen));
        let mut preset: Option<(StopReason, String)> = None;
        // An exit nobody can prove is never `done` (infra: retried when the
        // job allows it, no strike against the node).
        let unknown_exit = || (StopReason { state: JobState::Interrupted, reason: k2_node_proto::share::codes::NODE_UPDATE.into() }, super::run::unknown_exit_detail(true, "it ended while no node watched"));
        let proc = match f.kind {
            RunKind::Unit => {
                // Only this attempt's own unit (its name is its key's).
                let unit = match (f.unit.clone(), crate::admin::jobs::unit_name(&key)) {
                    (Some(u), Some(want)) if u == want => u,
                    _ => {
                        crate::nlog!("job {job} gen {gen}: its run facts name another unit; not adopted");
                        preset = Some(unknown_exit());
                        crate::admin::jobs::unit_name(&key).unwrap_or_default()
                    }
                };
                // C23: a unit systemd already forgot ended with no exit.
                // The wrapper's rc file proves an exit even then (the wait
                // reads it first).
                let rc = f.rc_file.clone();
                if preset.is_none() && rc.as_deref().and_then(crate::wall::read_rc).is_none() && self.unit_status(&unit).await.is_some_and(|s| !s.loaded) {
                    preset = Some(unknown_exit());
                }
                Proc::Unit { unit, last: None, cg: None, rc }
            }
            RunKind::Holder => {
                let h = f.holder.clone().expect("sorted: a holder row has holder facts");
                let dir = self.hold_dir(t, &key);
                if f.hold_dir.as_ref() != Some(&dir) {
                    crate::nlog!("job {job} gen {gen}: its run facts name another holder folder; using {}", dir.display());
                }
                if crate::hold::read_exit(&dir).is_none() && !crate::hold::alive(h.pid, h.start) {
                    // C7: the holder is gone and never said how the job
                    // ended: whatever is left of its group goes.
                    crate::hold::kill_job_group(&h);
                    preset = Some((
                        StopReason { state: JobState::Interrupted, reason: k2_node_proto::share::codes::NODE_UPDATE.into() },
                        "the job's holder is gone and never said how the job ended; its group was stopped".into(),
                    ));
                }
                Proc::Holder { facts: h, dir, gone: false, timeout: false }
            }
            RunKind::Provisional => unreachable!("sorted: provisional rows are never adoptable"),
        };
        let journal_path = t.paths.journal(&job, gen);
        let mut trimmed = 0;
        let mut journal = match JournalWriter::reopen_trimming(&journal_path, a.plan.limits.log_cap_bytes) {
            Ok((j, cut)) => {
                trimmed = cut;
                j
            }
            Err(e) => {
                crate::nlog!("job {job} gen {gen}: reopen its journal: {e}; a new one starts");
                match JournalWriter::create(&journal_path, a.plan.limits.log_cap_bytes) {
                    Ok(j) => j,
                    Err(e) => {
                        crate::nlog!("job {job} gen {gen}: no journal ({e}); stopping it");
                        let mut p = proc;
                        self.stop_unadopted(&mut p).await;
                        let _ = t.ledger.lock().unwrap().finish(&job, gen, JobState::Interrupted, Some(k2_node_proto::share::codes::NODE_UPDATE), Some(&e), None, row.log_seq, self.now());
                        return;
                    }
                }
            }
        };
        journal.dropped = f.log_dropped;
        let sys = |j: &mut JournalWriter, m: String| {
            let _ = j.append(LogStream::Sys, format!("[k2-node] {m}\n").as_bytes());
        };
        let at = k2_node_proto::provenance::rfc3339(self.now()).unwrap_or_else(|_| format!("unix {}", self.now()));
        if trimmed > 0 {
            sys(&mut journal, format!("{trimmed} bytes of this job's log from before the update (adopted at {at}) were unreadable and are lost"));
        }
        // An end decided here (no exit to wait for) is said in the log too.
        if let Some((_, d)) = &preset {
            sys(&mut journal, d.clone());
        }
        let mut outs: Vec<(OutSrc, LogStream)> = Vec::new();
        for (sf, stream, name) in [(f.out.as_ref(), LogStream::Out, "stdout"), (f.err.as_ref(), LogStream::Err, "stderr")] {
            let Some(sf) = sf else {
                sys(&mut journal, format!("this job's {name} after the update (adopted {at}) was lost: the last k2-node left no record of where it went"));
                continue;
            };
            match crate::spool::reopen(sf) {
                Ok(file) => outs.push((OutSrc::Spool(crate::spool::Tail::new(file, sf.off)), stream)),
                Err(e) => sys(&mut journal, format!("this job's {name} after the update was lost (adopted at {at}; what it wrote before is above): {e}")),
            }
        }
        // Back in the running map with its reservation (C9), its port block,
        // and its place in the node queue's accounting.
        let (stop_tx, stop_rx) = watch::channel(None);
        {
            let mut jobs = self.jobs.lock().unwrap();
            jobs.insert(
                (t.slot, job.clone()),
                RunningJob {
                    generation: gen,
                    cpu_millis: a.plan.limits.cpu_millis,
                    mem_bytes: self.plan_mem(&a.plan),
                    exclusive: a.plan.exclusive,
                    stop: stop_tx,
                    seq: self.job_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                    gate: a.plan.tier_or_class() == k2_node_proto::tiers::Tier::Ci,
                    workspace: a.plan.workspace_id.clone(),
                    secret: false,
                    uid: Default::default(),
                    port_block: f.port_block,
                    adoptable: true,
                    rust: f.rust.clone(),
                    gpus: a.plan.gpu.map_or(0, |g| g.count),
                    ends_by: Some(f.deadline),
                },
            );
        }
        let caps = self.queue_caps();
        self.fairq.started(t.slot, &a, self.now(), &caps, Default::default(), self.gpu_mem_counted(&a.plan));
        self.set_ci_run(t, &job, gen, f.ci_run.clone());
        let lease = f.lease.as_ref().map(|l| {
            let l = l.lease();
            if let Some(n) = l.slot {
                self.slots.lock().unwrap().mark_busy(&l.project_key, n);
                self.rehold_slot(l.dir.clone(), t.slot, &job, gen);
            }
            l
        });
        if let Some(h) = &f.job_cache {
            self.job_cache_readopt(t.slot, &job, gen, h);
        }
        if f.smoke {
            // The lock names the last process's pid: it's ours now.
            let path = self.local.lock().unwrap().policy.write_smoke_lock.clone();
            if let Some(p) = path {
                crate::locks::clear_stale_smoke(&p);
                let now = self.now();
                self.smoke.lock().unwrap().acquire(&p, &job, now);
            }
        }
        sys(&mut journal, format!("adopted by k2-node {} (started by k2-node {}); the job kept running through the update", super::NODE_VERSION, f.node_version));
        let egress = f.egress.clone();
        if let Some(e) = &egress {
            self.egress_reserve(e.port());
        }
        self.status.lock().unwrap().adopted.push(crate::status::AdoptedJob { job: key.clone(), from: f.node_version.clone() });
        crate::nlog!("job {job} gen {gen}: adopted ({:?}, started by k2-node {})", f.kind, f.node_version);
        let remaining = (f.deadline - self.now()).max(0) as u64;
        let (preset, preset_detail) = match preset {
            Some((r, d)) => (Some(r), Some(d)),
            None => (None, None),
        };
        let live = Live {
            dirs,
            cwd: f.cwd.clone(),
            target: f.target.clone(),
            src_ran: row.src.clone(),
            lease,
            proc,
            outs,
            journal,
            redactor: None,
            mem_limit: f.mem_limit,
            easy: f.easy,
            tools_used: f.tools_used.clone(),
            deadline: std::time::Instant::now() + Duration::from_secs(remaining),
            facts: Some(Arc::new(Mutex::new(f))),
            preset,
            preset_detail,
            adopted: true,
            gpu: None,
            host_start: None,
            egress,
        };
        self.jobs_changed();
        let (node, tenant) = (self.clone(), t.clone());
        tokio::spawn(async move { node.supervise(tenant, a, live, stop_rx).await });
    }

    /// A job this process can't take over: stop its process.
    async fn stop_unadopted(&self, p: &mut Proc) {
        match p {
            Proc::Unit { unit, .. } => {
                let _ = self.job_op(crate::admin::jobs::JobOp::Release { unit: unit.clone() }, vec![], Duration::from_secs(60)).await;
            }
            Proc::Holder { facts, .. } => {
                crate::hold::terminate(facts.pid, facts.start);
                crate::hold::kill_job_group(facts);
            }
            Proc::Local { pgid, .. } => kill_job_group(*pgid),
        }
    }

    /// Spool files and holder folders no adopted job of `t` owns: left by
    /// jobs that ended or were stopped while no node ran (§5.1).
    fn sweep_run_leftovers(&self, t: &Tenant, keep: &[String]) {
        let spool = t.paths.state().join("spool");
        if let Ok(rd) = std::fs::read_dir(&spool) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                let key = name.rsplit_once('.').map(|(k, _)| k.to_string()).unwrap_or_default();
                if !keep.contains(&key) && e.file_type().is_ok_and(|ft| ft.is_file() || ft.is_symlink()) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        // Mac no-lan proxies of jobs no one adopted: stopped, folders gone.
        if let Ok(rd) = std::fs::read_dir(t.paths.state().join("egress")) {
            for e in rd.flatten() {
                let key = e.file_name().to_string_lossy().into_owned();
                if keep.contains(&key) {
                    continue;
                }
                if let Some(f) = crate::egress::proc::read_facts(&e.path()) {
                    crate::egress::proc::terminate(&f);
                }
                if e.file_type().is_ok_and(|ft| ft.is_dir()) {
                    let _ = std::fs::remove_dir_all(e.path());
                } else {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let hold = t.paths.state().join("hold");
        if let Ok(rd) = std::fs::read_dir(&hold) {
            for e in rd.flatten() {
                let key = e.file_name().to_string_lossy().into_owned();
                if keep.contains(&key) {
                    continue;
                }
                if e.file_type().is_ok_and(|ft| ft.is_dir()) {
                    let _ = std::fs::remove_dir_all(e.path());
                } else {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// §5.4: this process stops for an update the executor said keeps jobs.
    /// Every job with `unit`/`holder` facts is left running (its tailers
    /// record how far the journal got); every other job stops with
    /// `node_update`. Waits (≤ 15 s) until each is off this process.
    /// Returns (kept, stopped).
    pub async fn detach_for_update(&self) -> (usize, usize) {
        let (mut kept, mut stopped) = (0, 0);
        {
            let jobs = self.jobs.lock().unwrap();
            for ((_, id), j) in jobs.iter() {
                if id.starts_with(super::LINGER_PREFIX) || j.stop.borrow().is_some() {
                    continue;
                }
                if j.adoptable {
                    j.stop.send_replace(Some(StopReason { state: JobState::Interrupted, reason: DETACH.into() }));
                    kept += 1;
                } else {
                    j.stop.send_replace(Some(StopReason { state: JobState::Interrupted, reason: k2_node_proto::share::codes::NODE_UPDATE.into() }));
                    stopped += 1;
                }
            }
        }
        for _ in 0..150 {
            let left = self.jobs.lock().unwrap().keys().filter(|(_, id)| !id.starts_with(super::LINGER_PREFIX)).count();
            if left == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        (kept, stopped)
    }

    /// C2, at start: every tenant slot with a ledger on disk. One whose
    /// server will open again (its `servers.toml` line, its pin and the
    /// line mark all still say so) keeps its rows for `add_tenant` to
    /// adopt, with a [`TENANT_ADOPT_WAIT`] watch; one that won't has its
    /// jobs stopped and their units released now, before anything of the
    /// slot is deleted.
    pub(super) async fn settle_tenant_slots(self: &Arc<Self>) {
        let file = crate::admin::servers::read_file(&self.layout().config).ok().flatten();
        for slot in 1..k2_node_proto::share::MAX_SLOTS {
            let tl = self.layout().tenant(slot);
            if !tl.ledger().is_file() || self.tenant(slot).is_some() {
                continue;
            }
            let returns = file.as_ref().and_then(|f| f.entry(slot)).is_some_and(|e| {
                let marked = std::fs::read_to_string(tl.state().join(crate::session::LINE_MARK_FILE)).is_ok_and(|m| m == crate::session::line_mark(e));
                let pin = crate::identity::read_tenant_pin(&tl.pin()).ok().flatten();
                marked && pin.is_some_and(|(p, _)| super::tenant::pin_serves(e, &p))
            });
            if returns {
                let node = self.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(node.opts.tenant_adopt_wait).await;
                    if node.tenant(slot).is_none() {
                        crate::nlog!("server slot {slot} didn't open again within {} s; stopping the jobs it left running", node.opts.tenant_adopt_wait.as_secs());
                        node.stop_slot_jobs(slot).await;
                    }
                });
            } else {
                self.stop_slot_jobs(slot).await;
            }
        }
    }

    /// Stop every job slot `slot` left running (it won't be adopted): the
    /// ledger rows end `node_update`, units are released, holders and
    /// groups stopped; its stand-ins hold the slot until they're gone.
    pub(super) async fn stop_slot_jobs(self: &Arc<Self>, slot: Slot) {
        if slot == OWNER_SLOT || self.tenant(slot).is_some() {
            return;
        }
        let t = match Tenant::open(self.layout(), slot) {
            Ok(t) => t,
            Err(e) => {
                crate::nlog!("server slot {slot}: can't open its ledger to stop its jobs: {e}");
                return;
            }
        };
        match super::tenant::reconcile(&t, &self.opts, &self.wall, false).await {
            Ok((lingering, _)) => {
                if !lingering.is_empty() {
                    crate::nlog!("server slot {slot}: its server won't come back; {} job unit(s) stopped", lingering.len());
                }
                self.hold_lingering(slot, lingering);
            }
            Err(e) => crate::nlog!("server slot {slot}: stopping its jobs: {e}"),
        }
        self.sweep_run_leftovers(&t, &[]);
    }
}

/// The update handoff (2026-11-16, job 265ae46f): a job left running by
/// the last k2-node is adopted, keeps writing, then ends. What the new
/// process reports must be what is proven: the exit systemd or the job
/// wrapper's rc file says, never `done` when neither can say.
#[cfg(all(test, target_os = "linux"))]
mod handoff_tests {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use k2_node_proto::frames::{JobState, LogStream};

    use super::super::Node;
    use crate::admin::exec::{LocalRequest, LocalResponse};
    use crate::admin::jobs::{JobAnswer, JobOp, UnitStatus};
    use crate::journal::{JournalReader, JournalWriter};
    use crate::runner::JobDirs;
    use crate::wall::Wall;

    /// What the fake root executor says about the job's unit: running
    /// until the test lets it end, then `end`; forgotten once released.
    #[derive(Clone)]
    struct Fake {
        ended: Arc<AtomicBool>,
        released: Arc<AtomicBool>,
        end: Arc<Mutex<UnitStatus>>,
        unit: String,
    }

    fn running() -> UnitStatus {
        UnitStatus { loaded: true, active_state: "active".into(), sub_state: "running".into(), ..Default::default() }
    }

    fn executor(sock: std::path::PathBuf, fake: Fake) {
        let _ = std::fs::remove_file(&sock);
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        std::thread::spawn(move || loop {
            let Ok((mut s, _)) = l.accept() else { break };
            let Ok(h) = crate::admin::server::read_frame(&mut s, 1 << 20) else { continue };
            let answer = match serde_json::from_slice::<LocalRequest>(&h) {
                Ok(LocalRequest::Job { job: JobOp::Status { unit } }) if unit == fake.unit => {
                    if fake.released.load(Ordering::SeqCst) {
                        // A released unit is forgotten at once.
                        JobAnswer::Status(UnitStatus::default())
                    } else if fake.ended.load(Ordering::SeqCst) {
                        JobAnswer::Status(fake.end.lock().unwrap().clone())
                    } else {
                        JobAnswer::Status(running())
                    }
                }
                // Any other unit (the host's own, listed by systemctl): gone.
                Ok(LocalRequest::Job { job: JobOp::Status { .. } }) => JobAnswer::Status(UnitStatus::default()),
                Ok(LocalRequest::Job { job: JobOp::Release { unit } | JobOp::Stop { unit } }) => {
                    if unit == fake.unit {
                        fake.released.store(true, Ordering::SeqCst);
                    }
                    JobAnswer::Done { detail: serde_json::json!({}) }
                }
                Ok(LocalRequest::Job { job: JobOp::KeyTaint { .. } }) => JobAnswer::KeyTaint { tainted: false },
                _ => JobAnswer::Refused(k2_node_proto::admin::AdminRefusal::new("not_configured", "the test executor answers status, release, stop")),
            };
            let _ = crate::admin::server::write_frame(&mut s, &serde_json::to_vec(&LocalResponse::Job(answer)).unwrap());
        });
    }

    async fn open(home: &std::path::Path, sock: &std::path::Path) -> Arc<Node> {
        let layout = crate::paths::Layout::new(home.join("home"), home.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        let mut o = super::super::NodeOptions::new(layout);
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.wall = Some(Wall::JobUser { user: "k2job".into() });
        o.exec_stdin = Some(true);
        o.admin_socket = sock.to_path_buf();
        o.cancel_grace = Duration::from_millis(100);
        o.rss_every = Duration::from_millis(50);
        o.unit_poll = Duration::from_millis(50);
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: false });
        Node::open(o).await.unwrap()
    }

    struct Ended {
        row: crate::ledger::Row,
        log: String,
        seqs: Vec<u64>,
    }

    /// The old k2-node started the job in a unit, journaled 11 records
    /// and detached for an update; the new one adopts it while it runs,
    /// the job writes more, then ends as `end` says. `rc`: the run facts
    /// name the wrapper's rc file; `Some("")` = named but never written,
    /// `Some(body)` = the wrapper wrote `body`.
    async fn handoff(tag: &str, end: UnitStatus, rc: Option<&str>) -> Ended {
        let d = crate::util::temp_dir(tag);
        let sock = crate::admin::server::short_sock(&d);
        let (job, gen) = ("hand", 1u32);
        let key = super::super::tenant::job_key(k2_node_proto::share::OWNER_SLOT, job, gen);
        let unit = crate::admin::jobs::unit_name(&key).unwrap();
        let fake = Fake { ended: Arc::default(), released: Arc::default(), end: Arc::new(Mutex::new(end)), unit: unit.clone() };
        executor(sock.clone(), fake.clone());

        // ── the old k2-node: the job runs, its first output is journaled ──
        let old = open(&d, &sock).await;
        let t = old.owner();
        let mut a = crate::ledger::tests::assign(job, gen);
        a.plan.limits.max_secs = 600;
        a.fence.plan_digest = a.plan.digest().unwrap();
        let dirs = JobDirs::new(t.paths.job_dir(job, gen));
        dirs.create().unwrap();
        std::fs::create_dir_all(dirs.root.join("exec")).unwrap();
        let spool_dir = t.paths.state().join("spool");
        let out = crate::spool::create(&spool_dir, &key, "out").unwrap();
        let err = crate::spool::create(&spool_dir, &key, "err").unwrap();
        let mut job_out = std::fs::File::from(out.writer.try_clone().unwrap());
        job_out.write_all(b"compiling\n").unwrap();
        let jp = t.paths.journal(job, gen);
        std::fs::create_dir_all(jp.parent().unwrap()).unwrap();
        {
            let mut j = JournalWriter::create(&jp, 1 << 20).unwrap();
            for i in 0..9 {
                j.append(LogStream::Sys, format!("[k2-node] setup line {i}\n").as_bytes()).unwrap();
            }
            j.append(LogStream::Out, b"compiling\n").unwrap();
            j.append(LogStream::Sys, b"[k2-node] k2-node 0.46.12 is restarting for an update; this job keeps running and the next k2-node picks it up\n").unwrap();
            assert_eq!(j.seq, 11, "the 11 lines the controller had");
        }
        let mut out_facts = serde_json::to_value(&out.facts).unwrap();
        out_facts["off"] = serde_json::json!(b"compiling\n".len());
        // JSON, as the old k2-node wrote it (0.46.12's facts have no rc file).
        let mut facts = serde_json::json!({
            "v": 1, "kind": "unit", "node_version": "0.46.12", "unit": unit,
            "out": out_facts, "err": serde_json::to_value(&err.facts).unwrap(),
            "cwd": dirs.root, "target": dirs.root, "mem_limit": 1u64 << 30,
            "deadline": old.now() + 600,
        });
        let rc_path = dirs.root.join("exec/rc.json");
        if rc.is_some() {
            facts["rc_file"] = serde_json::json!(rc_path);
        }
        {
            let l = t.ledger.lock().unwrap();
            l.insert(&a, old.opts.clock.as_ref()).unwrap();
            l.set_running(job, gen, 0, None, old.now()).unwrap();
            l.set_run(job, gen, &serde_json::to_string(&facts).unwrap()).unwrap();
        }
        drop((t, old, out.reader, err.reader));

        // ── the new k2-node adopts it while it still runs ──
        let new = open(&d, &sock).await;
        let t = new.owner();
        assert!(new.status.lock().unwrap().adopted.iter().any(|x| x.job == key), "adopted at start, not ended");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let row = t.ledger.lock().unwrap().get(job, gen).unwrap().unwrap();
        assert_eq!(row.state, JobState::Running, "still running after the handoff: {row:?}");
        // The job writes on through the update, then ends.
        job_out.write_all(b"test result: ok. 12 passed\n").unwrap();
        job_out.write_all(b"== job rc=?\n").unwrap();
        drop(job_out);
        if let Some(body) = rc.filter(|b| !b.is_empty()) {
            std::fs::write(&rc_path, body).unwrap();
        }
        fake.ended.store(true, Ordering::SeqCst);
        let t0 = std::time::Instant::now();
        let row = loop {
            let r = t.ledger.lock().unwrap().get(job, gen).unwrap().unwrap();
            if r.state.is_terminal() {
                break r;
            }
            assert!(t0.elapsed() < Duration::from_secs(30), "the adopted job never ended: {r:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        let mut reader = JournalReader::new(jp.clone());
        let recs = reader.read_more(10_000).unwrap();
        let log = recs.iter().map(|r| String::from_utf8_lossy(&r.data).into_owned()).collect::<String>();
        let seqs = recs.iter().map(|r| r.seq).collect();
        let _ = std::fs::remove_file(&sock);
        Ended { row, log, seqs }
    }

    /// What every handoff keeps: the adoption is in the log, the output
    /// after the update reached the journal, and the journal's records run
    /// 1, 2, 3… with no gap (the controller stores a record only when it
    /// is the next one).
    fn output_kept(e: &Ended) {
        assert!(e.log.contains("adopted by k2-node"), "{}", e.log);
        assert!(e.log.contains("test result: ok. 12 passed\n") && e.log.contains("== job rc=?\n"), "the output after the update: {}", e.log);
        let want: Vec<u64> = (1..=e.seqs.len() as u64).collect();
        assert_eq!(e.seqs, want, "journal records without a gap");
    }

    fn exit_of(r: &crate::ledger::Row) -> Option<(Option<i32>, Option<i32>)> {
        r.exit.as_ref().map(|x| (x.code, x.signal))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_job_that_exits_nonzero_is_done_with_that_exit() {
        let end = UnitStatus { loaded: true, active_state: "failed".into(), sub_state: "failed".into(), result: "exit-code".into(), main_code: 1, main_status: 3, ..Default::default() };
        let e = handoff("handoff-nonzero", end, None).await;
        assert_eq!((e.row.state, e.row.reason.as_deref()), (JobState::Done, None), "{:?}", e.row);
        assert_eq!(exit_of(&e.row), Some((Some(3), None)), "{:?}", e.row);
        output_kept(&e);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_job_that_exits_zero_is_done_with_exit_zero() {
        let end = UnitStatus { loaded: true, active_state: "active".into(), sub_state: "exited".into(), result: "success".into(), main_code: 1, main_status: 0, ..Default::default() };
        let e = handoff("handoff-zero", end, None).await;
        assert_eq!((e.row.state, e.row.reason.as_deref()), (JobState::Done, None), "{:?}", e.row);
        assert_eq!(exit_of(&e.row), Some((Some(0), None)), "{:?}", e.row);
        output_kept(&e);
    }

    /// The unit was forgotten by the time it ended (no `ExecMainCode`) and
    /// nothing else recorded the exit: never `done`. It ends
    /// `interrupted/node_update` (infra: retried when the job allows it)
    /// and says why, in the row and in the log.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_adopted_job_whose_exit_nobody_can_prove_is_never_done() {
        let e = handoff("handoff-unknown", UnitStatus::default(), None).await;
        assert_ne!(e.row.state, JobState::Done, "an unknown exit reported as done: {:?}", e.row);
        assert_eq!((e.row.state, e.row.reason.as_deref()), (JobState::Interrupted, Some(k2_node_proto::share::codes::NODE_UPDATE)), "{:?}", e.row);
        assert_eq!(exit_of(&e.row), None, "no exit is made up: {:?}", e.row);
        let detail = e.row.detail.clone().unwrap_or_default();
        assert!(detail.contains("exit is unknown") && detail.contains("Rerun it"), "{detail}");
        assert!(e.log.contains("exit is unknown"), "the log says it too: {}", e.log);
        output_kept(&e);
    }

    /// The same, but the job wrapper recorded the exit in its rc file:
    /// that proves it, with systemd's record gone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_wrappers_rc_file_proves_the_exit_when_systemd_forgot_the_unit() {
        let e = handoff("handoff-rc", UnitStatus::default(), Some(r#"{"v":1,"code":7}"#)).await;
        assert_eq!((e.row.state, e.row.reason.as_deref()), (JobState::Done, None), "{:?}", e.row);
        assert_eq!(exit_of(&e.row), Some((Some(7), None)), "{:?}", e.row);
        output_kept(&e);
    }

    /// GH#88 (0.46.20): the rc file says the shim's own check failed (its
    /// loopback): the node's sandbox, so the end is `failed/node_selfcheck`
    /// (infra, held against the node), never `done` with the job's exit 69.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_failed_shim_check_ends_failed_node_selfcheck_not_done() {
        let e = handoff("handoff-selfcheck", UnitStatus::default(), Some(r#"{"v":1,"code":69,"check":"loopback"}"#)).await;
        assert_eq!((e.row.state, e.row.reason.as_deref()), (JobState::Failed, Some(super::super::run::SELFCHECK_FAILED)), "{:?}", e.row);
        let detail = e.row.detail.clone().unwrap_or_default();
        assert!(detail.contains("loopback check") && detail.contains("not the job"), "{detail}");
        assert!(e.log.contains("[k2-node] nothing of the job ran"), "the log says it too: {}", e.log);
        output_kept(&e);
    }

    /// The facts name an rc file the wrapper never wrote (it was killed
    /// before it could): systemd's record of the kill is the proof.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_rc_file_named_but_never_written_falls_back_to_systemd() {
        let end = UnitStatus { loaded: true, active_state: "failed".into(), sub_state: "failed".into(), result: "signal".into(), main_code: 2, main_status: 9, ..Default::default() };
        let e = handoff("handoff-rc-missing", end, Some("")).await;
        assert_eq!(e.row.state, JobState::Done, "{:?}", e.row);
        assert_eq!(exit_of(&e.row), Some((None, Some(9))), "killed: systemd says so: {:?}", e.row);
        output_kept(&e);
    }
}
