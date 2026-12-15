//! Housekeeping verbs the node runs itself, from the fixed list
//! (prd-k2-node-admin-v1 §7.6, S9): `ps`, `jobs.kill`, `gc`, and the
//! stuck-job watch (no output and no CPU for a while → an alert in
//! health, never a kill). All of it is the node user's own files and
//! processes; nothing here needs root.

use std::collections::HashMap;
use std::path::Path;

use k2_node_proto::admin::{code, AdminRefusal};
use k2_node_proto::health::StuckJob;
use serde_json::{json, Value};

use crate::node::{Node, Tenant};

/// A job counts as stuck after this long with no output and no CPU.
pub const STUCK_SECS: i64 = 30 * 60;
/// `gc` default and floor for "older than N days".
pub const GC_DEFAULT_DAYS: i64 = 3;

fn bad(m: impl Into<String>) -> AdminRefusal {
    AdminRefusal::new(code::BAD_ARGS, m)
}

/// CPU milliseconds a job's process group has used: `/proc` on Linux,
/// libproc on macOS, `ps` only when those can't say
/// ([`crate::jobstat::ps_group`]). `None`: the group has no process left,
/// or nothing could read it.
fn group_cpu_ms(pgid: i32) -> Option<u64> {
    let procs = crate::jobstat::ps_group(pgid).filter(|v| !v.is_empty())?;
    Some(procs.iter().map(|p| p.cpu_ms).sum::<u64>())
}

/// [`group_cpu_ms`] in whole seconds (`ps`'s column).
fn group_cpu_secs(pgid: i32) -> Option<u64> {
    group_cpu_ms(pgid).map(|ms| ms / 1000)
}

fn mtime(p: &Path) -> Option<i64> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(m.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}

/// One row per running job, every tenant's (with its tenant).
fn running_rows(node: &Node) -> Vec<(std::sync::Arc<Tenant>, crate::ledger::Row, Option<i64>)> {
    let running = node.running_by_tenant();
    let mut out = Vec::new();
    for t in node.tenants() {
        let Some(ids) = running.get(&t.slot) else { continue };
        let l = t.ledger.lock().unwrap();
        for id in ids {
            if let Ok(Some(r)) = l.latest(id) {
                let pid = l.pid(&r.job_id, r.generation).ok().flatten();
                out.push((t.clone(), r, pid));
            }
        }
    }
    out
}

/// Tracks CPU per job between calls (for the stuck watch), by
/// `(slot, job_id, generation)`, and where each running job's CPU is read
/// (the run loop says so when it starts watching: a Linux job unit's
/// cgroup has no process group of the node's, 0.47.6).
#[derive(Default)]
pub struct StuckTrack {
    seen: std::sync::Mutex<HashMap<StuckKey, (u64, i64)>>,
    sources: std::sync::Mutex<HashMap<StuckKey, crate::jobstat::Source>>,
}

impl StuckTrack {
    /// The run loop's usage source for one attempt (a unit's cgroup, a
    /// leaf, a process group).
    pub fn note_source(&self, slot: u8, job_id: &str, generation: u32, source: crate::jobstat::Source) {
        self.sources.lock().unwrap().insert((slot, job_id.to_string(), generation), source);
    }

    fn source(&self, key: &StuckKey) -> Option<crate::jobstat::Source> {
        self.sources.lock().unwrap().get(key).cloned()
    }
}

/// A running job's CPU so far (ms): from where the run loop reads it (a
/// cgroup's `cpu.stat`, or its process group), else from the ledger's pid
/// (an adopted job before its loop said). `None`: unreadable (a job unit
/// has pid 0 in the ledger, so the pid alone never reads it).
pub fn job_cpu_ms(source: Option<&crate::jobstat::Source>, pid: Option<i64>) -> Option<u64> {
    use crate::jobstat::Source;
    match source {
        Some(Source::Cgroup(d)) => crate::jobstat::read_cgroup(d).cpu_usec.map(|u| u / 1000),
        Some(Source::Group(g)) if *g > 1 => group_cpu_ms(*g),
        Some(Source::Group(_)) | Some(Source::None) | None => pid.filter(|p| *p > 1).and_then(|p| i32::try_from(p).ok()).and_then(group_cpu_ms),
    }
}

/// `(slot, job_id, generation)`.
type StuckKey = (u8, String, u32);

/// How long a job must be silent and idle to count as stuck: `STUCK_SECS`,
/// or its own stall window when that is longer. `None`: the job has no
/// stall window (`--stall-timeout off`, or a wall clock that ends it
/// first), so its owner chose silence and it is never called stuck.
pub fn stuck_window(stall_secs: Option<u64>) -> Option<i64> {
    stall_secs.filter(|s| *s > 0).map(|s| STUCK_SECS.max(i64::try_from(s).unwrap_or(i64::MAX)))
}

/// One job's stuck check. `seen`: its CPU (ms) at the last check and when
/// that last changed; `cpu_ms`: its CPU now (`None`: unreadable, and then
/// it is never called stuck: idleness can't be told). Returns what to
/// remember and, when silent and idle for its whole window, its quiet
/// seconds. Any CPU used since the last check, even under a second, counts
/// as work (the run loop's own stall rule is the stricter one).
pub fn stuck_check(seen: Option<(u64, i64)>, cpu_ms: Option<u64>, now: i64, last_out: i64, stall_secs: Option<u64>) -> (Option<(u64, i64)>, Option<u64>) {
    let (Some(window), Some(c)) = (stuck_window(stall_secs), cpu_ms) else { return (seen, None) };
    let seen = match seen {
        Some((was, at)) if was == c => (was, at),
        _ => (c, now),
    };
    let quiet = now - last_out.max(seen.1);
    // The one "silent and idle" rule (the run loop's stall arm uses it
    // too, with the job's own CPU: CE-10, D4).
    let stuck = crate::jobstat::silent_and_idle((now - last_out).max(0) as u64, (now - seen.1).max(0) as u64, window as u64);
    (Some(seen), stuck.then_some(quiet.max(0) as u64))
}

/// Jobs quiet (no journal write) and idle (no CPU change) for their stuck
/// window ([`stuck_window`]).
pub fn stuck_jobs(node: &Node) -> Vec<StuckJob> {
    let now = node.now();
    let rows = running_rows(node);
    if rows.is_empty() {
        node.stuck_track.seen.lock().unwrap().clear();
        node.stuck_track.sources.lock().unwrap().clear();
        return vec![];
    }
    let live = |k: &StuckKey| rows.iter().any(|(t, r, _)| t.slot == k.0 && r.job_id == k.1 && r.generation == k.2);
    node.stuck_track.sources.lock().unwrap().retain(|k, _| live(k));
    let mut track = node.stuck_track.seen.lock().unwrap();
    track.retain(|k, _| live(k));
    let mut out = Vec::new();
    for (t, r, pid) in rows {
        let key = (t.slot, r.job_id.clone(), r.generation);
        let cpu = job_cpu_ms(node.stuck_track.source(&key).as_ref(), pid);
        let last_out = mtime(&t.paths.journal(&r.job_id, r.generation)).or(r.started_at).unwrap_or(now);
        let (seen, stuck) = stuck_check(track.get(&key).copied(), cpu, now, last_out, r.plan.stall_secs);
        match seen {
            Some(v) => {
                track.insert(key, v);
            }
            None => {
                track.remove(&key);
            }
        }
        if let Some(quiet_secs) = stuck {
            out.push(StuckJob { job_id: r.job_id.clone(), generation: r.generation, quiet_secs });
        }
    }
    out
}

/// `ps`: the node's running jobs.
pub fn ps(node: &Node) -> Value {
    let now = node.now();
    let rows: Vec<Value> = running_rows(node)
        .into_iter()
        .map(|(t, r, pid)| {
            let last_out = mtime(&t.paths.journal(&r.job_id, r.generation));
            json!({
                "job_id": r.job_id, "generation": r.generation, "state": r.state.as_str(),
                "workspace": r.plan.workspace_label, "requested_by": r.plan.requested_by,
                "argv0": r.plan.argv.first(), "started_at": r.started_at, "pid": pid,
                "cpu_secs": pid.and_then(|p| group_cpu_secs(p as i32)),
                "quiet_secs": last_out.map(|t| (now - t).max(0)), "log_seq": r.log_seq,
            })
        })
        .collect();
    json!({"jobs": rows, "stuck": stuck_jobs(node)})
}

/// `jobs.kill {job_id, why?}`: stop a K2 job's process group (as a
/// cancel). Its end says the node's owner stopped it, and `why` (0.47.6,
/// [`super::kill_note`]).
pub fn kill(node: &std::sync::Arc<Node>, args: &Value) -> Result<Value, AdminRefusal> {
    super::exec::only_keys(args, &["job_id", "why"])?;
    let job = super::exec::str_arg(args, "job_id")?;
    let why = super::kill_note::why_arg(args).map_err(bad)?;
    let row = running_rows(node).into_iter().find(|(_, r, _)| r.job_id == job).map(|(t, r, _)| (t, r));
    let (t, r) = row.ok_or_else(|| bad("that job is not running on this node"))?;
    super::kill_note::put(&r.job_id, r.generation, super::kill_note::detail(why.as_deref()));
    node.cancel(&t, &r.job_id, r.generation, super::kill_note::ADMIN_KILL);
    Ok(json!({"job_id": r.job_id, "generation": r.generation, "stopping": true}))
}

fn dir_bytes(p: &Path) -> u64 {
    let Ok(m) = std::fs::symlink_metadata(p) else { return 0 };
    if !m.is_dir() {
        return m.len();
    }
    std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| dir_bytes(&e.path())).sum()).unwrap_or(0)
}

fn remove(p: &Path, freed: &mut u64, n: &mut u32) {
    let b = dir_bytes(p);
    if std::fs::remove_dir_all(p).is_ok() {
        *freed += b;
        *n += 1;
    }
}

/// `gc {older_days?, toolchains?}`: job trees, idle warm slots and idle
/// projects' build caches older than N days (default 3, at least 1); download caches with
/// `toolchains: true`. Never touches a running job or a busy slot.
pub async fn gc(node: &Node, args: &Value) -> Result<Value, AdminRefusal> {
    super::exec::only_keys(args, &["older_days", "toolchains"])?;
    let days = match args.get("older_days") {
        None => GC_DEFAULT_DAYS,
        Some(v) => v.as_i64().filter(|d| *d >= 1).ok_or_else(|| bad("older_days must be an integer ≥ 1"))?,
    };
    let toolchains = match args.get("toolchains") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("toolchains must be true or false"))?,
    };
    gc_run(node, days, toolchains).await
}

/// The `gc` work. `days` 0 (only the owner's own `k2-node gc
/// --older-days 0`) takes every ended job's tree and every idle warm slot.
pub async fn gc_run(node: &Node, days: i64, toolchains: bool) -> Result<Value, AdminRefusal> {
    let cutoff = node.now() - days.max(0) * 86400;
    let (mut freed, mut job_dirs, mut slots, mut caches) = (0u64, 0u32, 0u32, 0u32);
    // Job trees: ended (terminal) before the cutoff, every tenant's.
    let running_by = node.running_by_tenant();
    let running = node.running_ids();
    for t in node.tenants() {
        let rows = t.ledger.lock().unwrap().all().unwrap_or_default();
        let mine = running_by.get(&t.slot).cloned().unwrap_or_default();
        for r in &rows {
            if !r.state.is_terminal() || r.cleaned || mine.contains(&r.job_id) || r.ended_at.is_none_or(|e| e > cutoff) || !k2_node_proto::frames::valid_job_id(&r.job_id) {
                continue;
            }
            let dir = t.paths.job_dir(&r.job_id, r.generation);
            if dir.exists() {
                node.reclaim_blocking(t.slot, &dir);
                remove(&dir, &mut freed, &mut job_dirs);
            }
            let _ = t.ledger.lock().unwrap().mark_cleaned(&r.job_id, r.generation);
        }
    }
    // Idle warm slots.
    for (dir, bytes) in node.gc_slots(cutoff) {
        freed += bytes;
        slots += 1;
        let _ = dir;
    }
    // Idle projects' build caches (sccache, cargo home, bun cache) no job
    // took since the cutoff (0.47.6).
    let project_caches = node.gc_project_caches(cutoff);
    freed += project_caches.iter().map(|(_, b)| b).sum::<u64>();
    if toolchains {
        if !running.is_empty() {
            return Err(AdminRefusal::new(code::BUSY, "jobs are running; clear toolchain caches when the node is idle"));
        }
        let t = node.layout().toolchains();
        for d in [t.join("mise-cache"), t.join("cargo/registry/cache")] {
            if d.exists() {
                remove(&d, &mut freed, &mut caches);
            }
        }
    }
    Ok(json!({"older_days": days, "freed_bytes": freed, "job_dirs": job_dirs, "slots": slots, "caches": caches, "project_caches": project_caches.len()}))
}

/// `k2-node gc` on the machine: the owner (a `k2nodectl` member, or
/// root) writes this into the config dir; the running node picks it up
/// within seconds, runs `gc` and answers in `run/gc-result.json`. Each
/// request id runs once.
pub const GC_REQUEST_FILE: &str = "gc-request.json";
pub const GC_RESULT_FILE: &str = "gc-result.json";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GcRequest {
    pub id: String,
    /// Ended jobs and idle warm slots older than this many days; 0 = all.
    pub older_days: i64,
    #[serde(default)]
    pub toolchains: bool,
    #[serde(default)]
    pub requested_by: Option<String>,
    #[serde(default)]
    pub requested_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GcOutcome {
    pub id: String,
    pub ok: bool,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub message: Option<String>,
    pub at: i64,
}

pub fn gc_request_path(layout: &crate::paths::Layout) -> std::path::PathBuf {
    layout.config.join(GC_REQUEST_FILE)
}

pub fn gc_result_path(layout: &crate::paths::Layout) -> std::path::PathBuf {
    layout.run().join(GC_RESULT_FILE)
}

pub fn read_gc_result(layout: &crate::paths::Layout) -> Option<GcOutcome> {
    serde_json::from_str(&std::fs::read_to_string(gc_result_path(layout)).ok()?).ok()
}

/// `k2-node gc …`: write the request (the config dir is the owner's).
pub fn write_gc_request(layout: &crate::paths::Layout, r: &GcRequest) -> Result<(), String> {
    if r.older_days < 0 {
        return Err("--older-days must be 0 or more".into());
    }
    let body = serde_json::to_vec_pretty(r).map_err(|e| e.to_string())?;
    crate::util::atomic_write(&gc_request_path(layout), &body, 0o660)
        .map_err(|e| format!("{e}\n{} is the machine owner's: run this as root (sudo) or as a member of the k2nodectl group", layout.config.display()))
}

/// Run the waiting `k2-node gc` request once (the config poll calls
/// this). True when one ran (or a bad one was answered).
pub async fn process_gc_request(node: &Node) -> bool {
    let layout = node.layout().clone();
    let Ok(text) = std::fs::read_to_string(gc_request_path(&layout)) else { return false };
    let at = node.now();
    let last = read_gc_result(&layout).map(|o| o.id);
    let (id, outcome) = match serde_json::from_str::<GcRequest>(&text) {
        Ok(r) if last.as_deref() == Some(r.id.as_str()) => return false,
        Ok(r) if r.older_days < 0 => (r.id.clone(), Err("older_days must be 0 or more".to_string())),
        Ok(r) => {
            crate::nlog!("gc request {} from {}: older than {} day(s){}", r.id, r.requested_by.clone().unwrap_or_default(), r.older_days, if r.toolchains { ", toolchains" } else { "" });
            (r.id.clone(), gc_run(node, r.older_days, r.toolchains).await.map_err(|e| e.message))
        }
        Err(e) => {
            let id = format!("bad-{}", &k2_node_proto::crypto::sha256_hex(text.as_bytes())[..16]);
            if last.as_deref() == Some(id.as_str()) {
                return false;
            }
            (id, Err(format!("{GC_REQUEST_FILE}: {e}")))
        }
    };
    let o = match outcome {
        Ok(v) => GcOutcome { id, ok: true, result: Some(v), message: None, at },
        Err(m) => GcOutcome { id, ok: false, result: None, message: Some(m), at },
    };
    match serde_json::to_vec_pretty(&o) {
        Ok(b) => {
            if let Err(e) = crate::util::atomic_write(&gc_result_path(&layout), &b, 0o644) {
                crate::nlog!("gc result: {e}");
            }
        }
        Err(e) => crate::nlog!("gc result: {e}"),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (e) The owner's `k2-node gc --older-days 0`: the running node takes
    /// every ended job's tree and idle warm slot, answers once per id, and
    /// leaves a running job alone.
    #[tokio::test]
    async fn the_owners_gc_request_runs_once_and_spares_running_work() {
        let d = crate::util::temp_dir("gc-req");
        let layout = crate::paths::Layout::new(d.join("home"), d.join("cfg"));
        layout.ensure().unwrap();
        std::fs::create_dir_all(&layout.config).unwrap();
        std::fs::write(layout.policy(), "availability = \"always\"\nforeign_locks = []\nwrite_smoke_lock = \"\"\ndisk_floor_gb = 0\nmax_parallel = 4\n").unwrap();
        crate::identity::write_pin(&layout.pin(), &crate::identity::Pin::for_test("n")).unwrap();
        let mut o = crate::node::NodeOptions::new(layout.clone());
        o.dev = true;
        o.health = false;
        o.keep_awake = false;
        o.use_cgroups = false;
        o.cancel_grace = std::time::Duration::from_millis(200);
        o.wall = Some(crate::wall::Wall::None { why: "t".into() });
        o.facts = Some(crate::config::MachineFacts { cores: 8, mem_bytes: 32 << 30, disk_total_bytes: 1 << 40, has_battery: false, is_macos: cfg!(target_os = "macos") });
        let n = Node::open(o).await.unwrap();
        // An ended job's tree, an idle warm slot, and a running job.
        let old = layout.job_dir("old", 1);
        std::fs::create_dir_all(old.join("home")).unwrap();
        std::fs::write(old.join("log"), "x").unwrap();
        {
            let owner = n.owner();
            let l = owner.ledger.lock().unwrap();
            l.insert(&crate::ledger::tests::assign("old", 1), &*n.opts.clock).unwrap();
            l.finish("old", 1, k2_node_proto::frames::JobState::Done, None, None, None, 0, n.now()).unwrap();
        }
        let slot = layout.project_cache("pk1").join("target-1");
        std::fs::create_dir_all(slot.join("debug")).unwrap();
        std::fs::write(slot.join("debug/app"), vec![0u8; 4096]).unwrap();
        // 0.47.6: an idle project's build caches go too.
        let pc = layout.project_cache("pk2");
        for d in ["bun-cache/pkg", "sccache/a", "cargo-home/registry"] {
            std::fs::create_dir_all(pc.join(d)).unwrap();
            std::fs::write(pc.join(d).join("f"), vec![0u8; 4096]).unwrap();
        }
        let mut a = crate::ledger::tests::assign("live", 1);
        a.plan.argv = vec!["/bin/sleep".into(), "30".into()];
        a.fence.plan_digest = a.plan.digest().unwrap();
        assert_eq!(n.on_assign(&n.owner(), a), Some(("live".into(), 1)));
        let t0 = std::time::Instant::now();
        while !layout.job_dir("live", 1).join("home").exists() {
            assert!(t0.elapsed() < std::time::Duration::from_secs(20), "the live job never started");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(!process_gc_request(&n).await, "no request: nothing runs");
        let req = GcRequest { id: "cli-0001".into(), older_days: 0, toolchains: false, requested_by: Some("owner".into()), requested_at: Some(1) };
        write_gc_request(&layout, &req).unwrap();
        assert!(process_gc_request(&n).await);
        let out = read_gc_result(&layout).unwrap();
        assert!(out.ok, "{out:?}");
        assert_eq!(out.id, "cli-0001");
        let r = out.result.unwrap();
        assert_eq!((r["job_dirs"].as_u64(), r["slots"].as_u64(), r["project_caches"].as_u64()), (Some(1), Some(1), Some(1)), "{r}");
        assert!(!old.exists() && !slot.exists());
        assert!(["bun-cache", "sccache", "cargo-home"].iter().all(|d| !pc.join(d).exists()), "the idle project's caches went");
        assert!(layout.job_dir("live", 1).exists(), "a running job's tree stays");
        assert!(!process_gc_request(&n).await, "the same id runs once");
        // A bad request is answered (once), not run.
        std::fs::write(gc_request_path(&layout), "{\"id\":\"x\",\"older_days\":-1}").unwrap();
        assert!(process_gc_request(&n).await);
        let out = read_gc_result(&layout).unwrap();
        assert!(!out.ok && out.message.unwrap().contains("0 or more"));
        assert!(!process_gc_request(&n).await, "answered once");
        assert!(write_gc_request(&layout, &GcRequest { older_days: -1, ..req }).is_err());
        n.stop_all(k2_node_proto::frames::JobState::Cancelled, "test_over");
    }

    /// 0.47.6: the stuck watch never contradicts the job's own stall
    /// policy. A job with no stall window (`--stall-timeout off`) is never
    /// stuck; one with a longer window than 30 min is stuck only past it;
    /// a job whose CPU can't be read is never stuck (it used to read as 0,
    /// so as idle); CPU under a second between checks still counts as work.
    #[test]
    fn the_stuck_watch_follows_the_jobs_stall_policy_and_its_real_cpu() {
        let hour = 3600;
        let run = |stall: Option<u64>, cpu: &dyn Fn(i64) -> Option<u64>| {
            // Silent from t=0; a check every 10 s for 3 hours.
            let mut seen = None;
            let mut first = None;
            for now in (0..=3 * hour).step_by(10) {
                let (s, stuck) = stuck_check(seen, cpu(now), now, 0, stall);
                seen = s;
                if stuck.is_some() && first.is_none() {
                    first = Some(now);
                }
            }
            first
        };
        let idle = |_: i64| Some(5_000);
        assert_eq!(run(Some(1800), &idle), Some(STUCK_SECS), "silent and idle: stuck at 30 min");
        assert_eq!(run(None, &idle), None, "--stall-timeout off: never stuck");
        assert_eq!(run(Some(0), &idle), None, "a zero window is off too");
        assert_eq!(run(Some(2 * hour as u64), &idle), Some(2 * hour), "its own longer window");
        assert_eq!(run(Some(600), &idle), Some(STUCK_SECS), "never sooner than 30 min");
        assert_eq!(run(Some(1800), &|_| None), None, "unreadable CPU is never read as idle");
        // Half a CPU-second per 10 s check (5% of one CPU): working.
        assert_eq!(run(Some(1800), &|now| Some(now as u64 * 50)), None, "sub-second CPU per check is work");
        assert_eq!(stuck_window(Some(60)), Some(STUCK_SECS));
        assert_eq!(stuck_window(Some(7200)), Some(7200));
        assert_eq!(stuck_window(None), None);
    }

    /// 0.47.6: a Linux job unit's ledger pid is 0, so its CPU is read from
    /// the cgroup the run loop watches; a pid of 0 or 1 alone reads
    /// nothing (never this node's own group).
    #[test]
    fn a_job_units_cpu_is_read_from_its_cgroup() {
        use crate::jobstat::Source;
        let cg = crate::util::temp_dir("stuck-unit-cg");
        std::fs::write(cg.join("cpu.stat"), "usage_usec 5000000\nuser_usec 4000000\nsystem_usec 1000000\n").unwrap();
        assert_eq!(job_cpu_ms(Some(&Source::Cgroup(cg.clone())), Some(0)), Some(5000), "the unit's cgroup");
        assert_eq!(job_cpu_ms(None, Some(0)), None, "pid 0 alone reads nothing");
        assert_eq!(job_cpu_ms(Some(&Source::None), Some(1)), None);
        assert_eq!(job_cpu_ms(Some(&Source::Cgroup(cg.join("gone"))), Some(0)), None, "a gone cgroup is unreadable, never 0");
        let t = StuckTrack::default();
        t.note_source(0, "j1", 2, Source::Cgroup(cg.clone()));
        assert_eq!(t.source(&(0, "j1".into(), 2)), Some(Source::Cgroup(cg)));
        assert_eq!(t.source(&(0, "j1".into(), 1)), None, "per attempt");
    }

    /// A group's CPU comes from the system's own tables, with no `ps`
    /// spawn: a live group answers, a group with no process does not.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_groups_cpu_is_read_for_a_live_group_and_absent_for_an_empty_one() {
        // SAFETY: getpgrp only reads this process's group id.
        let own = unsafe { libc::getpgrp() };
        // Burn a little CPU so the answer can't be a default: until this
        // process's own CPU time (not the wall clock, which a busy or
        // CPU-capped node stretches) has grown 1.2 s. A 30 s wall cap fails
        // loudly rather than spinning forever.
        fn process_cpu() -> std::time::Duration {
            let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY: clock_gettime writes one timespec we own.
            let rc = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
            assert_eq!(rc, 0, "clock_gettime(CLOCK_PROCESS_CPUTIME_ID) failed");
            std::time::Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
        }
        let cpu0 = process_cpu();
        let wall0 = std::time::Instant::now();
        let mut x = 0u64;
        while process_cpu() - cpu0 < std::time::Duration::from_millis(1200) {
            for _ in 0..100_000 {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
            }
            assert!(
                wall0.elapsed() < std::time::Duration::from_secs(30),
                "1.2 s of CPU took over 30 s of wall time: the node is too starved for this test"
            );
        }
        std::hint::black_box(x);
        let secs = group_cpu_secs(own).expect("this test's own group has processes");
        assert!(secs >= 1, "the group burned over a second of CPU, got {secs}");
        // A child that has exited and been reaped: its pid names no group.
        let mut child = std::process::Command::new("/bin/sh").args(["-c", "exit 0"]).spawn().expect("spawn sh");
        let gone = child.id() as i32;
        child.wait().expect("wait");
        assert_eq!(group_cpu_secs(gone), None, "an empty group has no CPU reading");
    }
}
