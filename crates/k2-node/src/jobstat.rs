//! What one running job uses, and the node around it (0.46.7).
//!
//! - **CE-14** peak memory and CPU time of the whole job: a cgroup's
//!   `memory.peak` / `memory.current` and `cpu.stat` (a Linux leaf or job
//!   unit), else the job's whole process tree ([`tree_pids`]: macOS libproc with
//!   each process's phys_footprint, or Linux `/proc` without a cgroup).
//! - **CE-10** (D4) the stall rule: a job is stalled only when it printed
//!   nothing **and** used under 1% of one CPU for the whole stall window.
//!   The same "silent and idle" rule the health stuck watch uses
//!   ([`silent_and_idle`]), here with the job's own CPU.
//! - **CE-19** the host stamp: load, CPUs, steal and other jobs at the
//!   job's start and end.
//! - **O2** (prd-compute-blacksmith-class-v1 §4.5.1, `job-stats`): a
//!   series, one point every [`STATS_EVERY_SECS`]: the job's CPU over the
//!   interval, its memory, its cumulative IO (`io.stat`), and the node's
//!   load; plus the cgroup's throttle counters (`cpu.stat`
//!   `nr_throttled` / `throttled_usec`) and OOM kills (`memory.events`).
//!   macOS (no cgroup): RSS and CPU from the process group, no IO, no
//!   throttle (no CPU limit there). No per-job network numbers: a cgroup
//!   doesn't give them cheaply.
//!
//! Readings are taken off the async runtime (`spawn_blocking`); the
//! [`ResWatch`] that folds them in is plain data, so it is tested without
//! processes.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use k2_node_proto::gens::{JobStats, StatPoint, STATS_EVERY_SECS, STATS_MAX_POINTS};
use k2_node_proto::results::{cpu_source, mem_source, HostSample, JobResources};
use k2_brand::PRODUCT_NAME;
use k2_brand::product_name;

/// Where a job's usage is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A cgroup v2 dir (a Linux leaf, or a job unit's `ControlGroup`).
    Cgroup(PathBuf),
    /// A process group (no cgroup: macOS, or Linux without delegation).
    Group(i32),
    /// Nothing readable (a unit whose cgroup an older executor didn't say).
    None,
}

/// One process of a job's group, from `ps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcUse {
    pub pid: i32,
    pub rss_bytes: u64,
    pub cpu_ms: u64,
}

/// One reading of a [`Source`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reading {
    /// `memory.peak` (Linux ≥ 5.19).
    pub mem_peak: Option<u64>,
    /// `memory.current`, or the group's summed RSS.
    pub mem_now: Option<u64>,
    /// 0.47.6: the cgroup's working set from `memory.stat`, without the
    /// page cache ([`crate::memwatch::parse_memory_stat`]).
    pub mem_working: Option<u64>,
    /// `cpu.stat` `usage_usec`.
    pub cpu_usec: Option<u64>,
    /// The group's processes (CPU per pid), when `ps` gave them.
    pub procs: Option<Vec<ProcUse>>,
    pub cgroup: bool,
    /// O2: `io.stat` read and written bytes, every device summed.
    pub io: Option<(u64, u64)>,
    /// O2: `cpu.stat` `nr_throttled` and `throttled_usec`.
    pub throttle: Option<(u64, u64)>,
    /// O2: `memory.events` `oom_kill`.
    pub oom_kills: Option<u64>,
    /// O2: the node's 1-minute load ×1000 when it was read.
    pub load1_milli: Option<u64>,
}

/// `cpu.stat` text → `usage_usec`.
pub fn parse_cpu_stat(text: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix("usage_usec ")).and_then(|v| v.trim().parse().ok())
}

/// `cpu.stat` text → (`nr_throttled`, `throttled_usec`), when both are
/// there (no CPU controller: none).
pub fn parse_cpu_throttle(text: &str) -> Option<(u64, u64)> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse::<u64>().ok());
    Some((get("nr_throttled ")?, get("throttled_usec ")?))
}

/// `io.stat` text → (read bytes, written bytes), every device summed. An
/// empty file (no IO yet) is (0, 0).
pub fn parse_io_stat(text: &str) -> (u64, u64) {
    let (mut r, mut w) = (0u64, 0u64);
    for kv in text.split_whitespace() {
        if let Some(v) = kv.strip_prefix("rbytes=").and_then(|v| v.parse::<u64>().ok()) {
            r = r.saturating_add(v);
        } else if let Some(v) = kv.strip_prefix("wbytes=").and_then(|v| v.parse::<u64>().ok()) {
            w = w.saturating_add(v);
        }
    }
    (r, w)
}

fn read_u64(p: &Path) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// Read a cgroup dir (blocking, a few small sysfs files).
pub fn read_cgroup(dir: &Path) -> Reading {
    let cpu_stat = std::fs::read_to_string(dir.join("cpu.stat")).ok();
    Reading {
        mem_peak: read_u64(&dir.join("memory.peak")),
        mem_now: read_u64(&dir.join("memory.current")),
        mem_working: std::fs::read_to_string(dir.join("memory.stat")).ok().as_deref().and_then(crate::memwatch::parse_memory_stat),
        cpu_usec: cpu_stat.as_deref().and_then(parse_cpu_stat),
        procs: None,
        cgroup: true,
        io: std::fs::read_to_string(dir.join("io.stat")).ok().map(|t| parse_io_stat(&t)),
        throttle: cpu_stat.as_deref().and_then(parse_cpu_throttle),
        oom_kills: std::fs::read_to_string(dir.join("memory.events")).ok().map(|t| crate::admin::jobs::parse_oom_kills(&t)),
        load1_milli: None,
    }
}

/// `[[dd-]hh:]mm:ss[.cc]` → milliseconds (macOS prints hundredths, Linux
/// procps whole seconds).
pub fn parse_cpu_time_ms(t: &str) -> Option<u64> {
    let (days, rest) = match t.split_once('-') {
        Some((d, r)) => (d.parse::<u64>().ok()?, r),
        None => (0, t),
    };
    let (whole, frac) = match rest.split_once('.') {
        Some((w, f)) => (w, f),
        None => (rest, ""),
    };
    let parts: Vec<u64> = whole.split(':').map(|p| p.parse::<u64>().ok()).collect::<Option<_>>()?;
    let secs = match parts.as_slice() {
        [m, s] => m * 60 + s,
        [h, m, s] => h * 3600 + m * 60 + s,
        _ => return None,
    };
    let frac_ms = if frac.is_empty() {
        0
    } else {
        let digits: String = frac.chars().take(3).collect();
        let n: u64 = digits.parse().ok()?;
        n * 10u64.pow(3 - digits.len() as u32)
    };
    Some((days * 86400 + secs) * 1000 + frac_ms)
}

/// `ps -A -o pid=,pgid=,rss=,time=` text → the processes of group `pgid`.
pub fn parse_ps_group(text: &str, pgid: i32) -> Vec<ProcUse> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(pid), Some(g), Some(rss), Some(t)) = (it.next(), it.next(), it.next(), it.next()) else { continue };
        if g.parse::<i32>().ok() != Some(pgid) {
            continue;
        }
        let (Ok(pid), Ok(kb), Some(ms)) = (pid.parse::<i32>(), rss.parse::<u64>(), parse_cpu_time_ms(t)) else { continue };
        out.push(ProcUse { pid, rss_bytes: kb * 1024, cpu_ms: ms });
    }
    out
}

/// `/proc/<pid>/stat` → (pgrp, CPU ticks, RSS pages). Its own user +
/// system time only (a reaped child's time is in its parent's `cutime`
/// too, and the child was counted under its own pid while it ran).
pub fn parse_proc_pid_stat(text: &str) -> Option<(i32, u64, u64)> {
    // `comm` may hold spaces and parens: the fields start after the last ')'.
    let rest = &text[text.rfind(')')? + 1..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    // f[0] = state (field 3), so field n is f[n - 3].
    let num = |n: usize| f.get(n - 3).and_then(|x| x.parse::<u64>().ok());
    let pgrp = f.get(2)?.parse::<i32>().ok()?;
    let ticks = num(14)? + num(15)?;
    Some((pgrp, ticks, num(24)?))
}

/// A job's tree from `/proc` (Linux without a cgroup; blocking): its
/// group, its session and their descendants ([`tree_pids`], GH#98), with
/// 10 ms CPU resolution, where procps' `time` has whole seconds. A
/// process whose `stat` is gone by the time it's read ended: not counted.
fn proc_group(pgid: i32) -> Option<Vec<ProcUse>> {
    let tck = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if tck <= 0 || page <= 0 {
        return None;
    }
    let mut rows = Vec::new();
    let mut used: HashMap<i32, ProcUse> = HashMap::new();
    for e in std::fs::read_dir("/proc").ok()?.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<i32>() else { continue };
        let Ok(text) = std::fs::read_to_string(e.path().join("stat")) else { continue };
        let (Some((_, ticks, pages)), Some((ppid, g, sid, _))) = (parse_proc_pid_stat(&text), crate::jobtree::parse_linux_stat(&text)) else { continue };
        rows.push(TreeRow { pid, ppid, pgid: g, sid });
        used.insert(pid, ProcUse { pid, rss_bytes: pages * page as u64, cpu_ms: ticks * 1000 / tck as u64 });
    }
    tree_usage(&tree_pids(&rows, pgid), |pid| used.get(&pid).copied().map_or(TreeRead::Gone, TreeRead::Use))
}

/// One process for the job-tree rule ([`tree_pids`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeRow {
    pub pid: i32,
    pub ppid: i32,
    pub pgid: i32,
    pub sid: i32,
}

/// The pids of a job's whole tree (GH#98, 0.46.20): its process group, its
/// session (a `setpgid` escape stays in it), and every descendant of those
/// (a `setsid` escape while its parent lives). A daemon that double-forked
/// to launchd (an `sccache` server) is not the job's and isn't counted.
/// The job's own rule ([`crate::jobtree`]) for the samples, without the
/// env and folder reads the end-of-job sweep makes.
pub fn tree_pids(rows: &[TreeRow], pgid: i32) -> Vec<i32> {
    if pgid <= 1 {
        return Vec::new();
    }
    let mut members: std::collections::BTreeSet<i32> = rows.iter().filter(|r| r.pid > 1 && (r.pgid == pgid || r.sid == pgid)).map(|r| r.pid).collect();
    loop {
        let more: Vec<i32> = rows.iter().filter(|r| r.pid > 1 && !members.contains(&r.pid) && members.contains(&r.ppid)).map(|r| r.pid).collect();
        if more.is_empty() {
            break;
        }
        members.extend(more);
    }
    members.into_iter().collect()
}

/// What one process of the tree reads as: its use, gone (it ended since the
/// table was read: not counted), or unreadable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeRead {
    Use(ProcUse),
    Gone,
    Unreadable,
}

/// The tree's processes, each read with `read`. **Never a partial list**
/// (GH#98): a process of the job that can't be read (another user's, when
/// the node user may not read it) makes the whole reading `None`, so the
/// caller falls back instead of reporting the few it could read (a 12 GB
/// build once read as ~0.1 GB that way).
pub fn tree_usage(pids: &[i32], read: impl Fn(i32) -> TreeRead) -> Option<Vec<ProcUse>> {
    let mut out = Vec::with_capacity(pids.len());
    for pid in pids {
        match read(*pid) {
            TreeRead::Use(p) => out.push(p),
            TreeRead::Gone => {}
            TreeRead::Unreadable => return None,
        }
    }
    Some(out)
}

/// A job's tree from libproc (macOS, GH#98): every process of its group,
/// its session and their descendants ([`tree_pids`]), each with its
/// `phys_footprint` (`proc_pid_rusage`: what macOS's memory pressure and
/// jetsam count, compressed memory included; resident size only where that
/// can't be read) and CPU in nanoseconds. No `ps` spawn every second. The
/// task times are Mach absolute time (ticks on Apple silicon), converted
/// with the timebase. `None` (the caller falls back) when the table can't
/// be read or any process of the tree can't ([`tree_usage`]).
#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc's mach timebase items point at the mach2 crate; the call is the same
pub(crate) fn libproc_group(pgid: i32) -> Option<Vec<ProcUse>> {
    let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
    if unsafe { libc::mach_timebase_info(&mut tb) } != 0 || tb.denom == 0 {
        return None;
    }
    let rows = mac::tree_rows()?;
    tree_usage(&tree_pids(&rows, pgid), |pid| mac::read(pid, (tb.numer, tb.denom)))
}

#[cfg(target_os = "macos")]
mod mac {
    use super::{ProcUse, TreeRead, TreeRow};

    /// `SZOMB` (sys/proc.h): a zombie has no task left to read.
    const SZOMB: u32 = 5;

    fn bsd(pid: i32) -> Result<libc::proc_bsdinfo, i32> {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: a zeroed out-struct of the size we pass.
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, &mut info as *mut _ as *mut libc::c_void, size) };
        if n == size {
            Ok(info)
        } else {
            Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0))
        }
    }

    /// Every live process (zombies left out): pid, parent, group, session.
    pub(super) fn tree_rows() -> Option<Vec<TreeRow>> {
        let mut pids: Vec<libc::c_int> = vec![0; 16384];
        let bytes = (pids.len() * std::mem::size_of::<libc::c_int>()) as libc::c_int;
        // SAFETY: a buffer of `bytes` bytes.
        let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr() as *mut libc::c_void, bytes) };
        if n <= 0 {
            return None;
        }
        pids.truncate(n as usize);
        let mut rows = Vec::with_capacity(pids.len());
        for pid in pids.into_iter().filter(|p| *p > 0) {
            // A process that ended since the list: not in the table.
            let Ok(info) = bsd(pid) else { continue };
            if info.pbi_status == SZOMB {
                continue;
            }
            // SAFETY: a plain query; -1 when the pid is gone.
            let sid = unsafe { libc::getsid(pid) };
            rows.push(TreeRow { pid, ppid: info.pbi_ppid as i32, pgid: info.pbi_pgid as i32, sid });
        }
        Some(rows)
    }

    /// One process: footprint and CPU, gone (ended or a zombie now), or
    /// unreadable (any other refusal, e.g. EPERM).
    pub(super) fn read(pid: i32, (numer, denom): (u32, u32)) -> TreeRead {
        let gone_or_unreadable = |errno: i32| match bsd(pid) {
            Err(e) if e == libc::ESRCH => TreeRead::Gone,
            Ok(i) if i.pbi_status == SZOMB => TreeRead::Gone,
            _ if errno == libc::ESRCH => TreeRead::Gone,
            _ => TreeRead::Unreadable,
        };
        let mut ti: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_taskinfo>() as libc::c_int;
        // SAFETY: a zeroed out-struct of the size we pass.
        let n = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, &mut ti as *mut _ as *mut libc::c_void, size) };
        if n != size {
            return gone_or_unreadable(std::io::Error::last_os_error().raw_os_error().unwrap_or(0));
        }
        let mut ru: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
        // SAFETY: a zeroed rusage_info_v2, the flavor that fills exactly it.
        let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, &mut ru as *mut libc::rusage_info_v2 as *mut libc::rusage_info_t) };
        let mem = if rc == 0 && ru.ri_phys_footprint > 0 { ru.ri_phys_footprint } else { ti.pti_resident_size };
        let ns = (ti.pti_total_user + ti.pti_total_system) as u128 * numer as u128 / u128::from(denom.max(1));
        TreeRead::Use(ProcUse { pid, rss_bytes: mem, cpu_ms: (ns / 1_000_000) as u64 })
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn libproc_group(_pgid: i32) -> Option<Vec<ProcUse>> {
    None
}

/// A job's group: `/proc` on Linux, libproc on macOS, else `ps` (blocking).
pub fn ps_group(pgid: i32) -> Option<Vec<ProcUse>> {
    if cfg!(target_os = "linux") {
        if let Some(v) = proc_group(pgid) {
            return Some(v);
        }
    }
    if let Some(v) = libproc_group(pgid).filter(|v| !v.is_empty()) {
        return Some(v);
    }
    let mut c = std::process::Command::new("/bin/ps");
    c.args(["-A", "-o", "pid=,pgid=,rss=,time="]).env_clear().env("LANG", "C");
    let text = crate::util::output_limited(c, Duration::from_secs(10)).ok()?;
    Some(parse_ps_group(&text, pgid))
}

/// One reading of `src` (blocking): a cgroup's files, or the group's
/// processes from the sampler (its summed RSS when it can't list them).
pub fn read_usage(src: &Source, sampler: &dyn crate::runner::RssSampler) -> Reading {
    let r = match src {
        Source::Cgroup(d) => read_cgroup(d),
        Source::Group(pgid) => match sampler.group_procs(*pgid) {
            Some(p) => Reading { procs: Some(p), ..Default::default() },
            None => Reading { mem_now: sampler.group_rss(*pgid), ..Default::default() },
        },
        Source::None => return Reading::default(),
    };
    Reading { load1_milli: Some(load1_milli()), ..r }
}

/// Silent and idle for the whole window: the one stuck/stall rule (the
/// health watch's `STUCK_SECS`, the run loop's stall timeout).
pub fn silent_and_idle(quiet: u64, idle: u64, window: u64) -> bool {
    quiet >= window && idle >= window
}

/// Folds readings into the job's usage and its last busy moment.
#[derive(Debug, Clone)]
pub struct ResWatch {
    pub source: Source,
    peak_sampled: Option<u64>,
    peak_kernel: Option<u64>,
    /// 0.47.6: the highest working set read (a cgroup's `memory.stat`)
    /// while the job ran, and how many such readings there were.
    peak_working: Option<u64>,
    working_samples: u32,
    cgroup: bool,
    /// cgroup: the last `usage_usec`.
    cpu_usec: Option<u64>,
    /// ps: the highest CPU seen per pid (a process that exits keeps its
    /// last reading, so the sum doesn't drop).
    per_pid: HashMap<i32, u64>,
    /// The CPU total and time of the previous reading (µs, ms since start).
    prev: Option<(u64, u64)>,
    /// When the job last used at least 1% of one CPU (ms since start).
    pub last_busy_ms: u64,
    /// When the last CPU reading was folded (ms since start): idleness is
    /// what the readings saw, never the time since one (a reader or node
    /// that lags under load doesn't make a busy job idle).
    pub last_read_ms: u64,
    /// Readings folded so far (with or without CPU in them).
    reads: u32,
    /// CPU of the last interval, in tenths of a percent of one CPU.
    pub last_rate_permille: u64,
    /// Two CPU readings arrived: the stall rule may use CPU.
    pub cpu_known: bool,
    /// O2: the job's series (one point per `series_every` seconds).
    series: Vec<StatPoint>,
    series_every: u32,
    /// The CPU total and time of the series' last point (µs, ms).
    series_prev: Option<(u64, u64)>,
    /// The latest cumulative counters (they only grow).
    throttle: Option<(u64, u64)>,
    oom_kills: Option<u64>,
}

/// The series is halved (every other point, twice the spacing) once it
/// holds this many, so a week-long job's memory stays small; the result's
/// own cap ([`JobStats::downsampled`]) is applied at the end.
pub const SERIES_KEEP: usize = 2 * STATS_MAX_POINTS;

impl ResWatch {
    pub fn new(source: Source) -> Self {
        Self {
            source,
            peak_sampled: None,
            peak_kernel: None,
            peak_working: None,
            working_samples: 0,
            cgroup: false,
            cpu_usec: None,
            per_pid: HashMap::new(),
            prev: None,
            last_busy_ms: 0,
            last_read_ms: 0,
            reads: 0,
            last_rate_permille: 0,
            cpu_known: false,
            series: Vec::new(),
            series_every: STATS_EVERY_SECS,
            series_prev: None,
            throttle: None,
            oom_kills: None,
        }
    }

    /// The job's total CPU so far, µs.
    fn cpu_total_usec(&self) -> Option<u64> {
        if self.cgroup {
            self.cpu_usec
        } else if self.per_pid.is_empty() {
            None
        } else {
            Some(self.per_pid.values().sum::<u64>() * 1000)
        }
    }

    /// Fold one reading taken `at_ms` after the job started. Returns the
    /// memory in use now (the macOS soft cap compares it).
    pub fn fold(&mut self, at_ms: u64, r: &Reading) -> Option<u64> {
        self.reads = self.reads.saturating_add(1);
        self.cgroup |= r.cgroup;
        if let Some(p) = r.mem_peak {
            self.peak_kernel = Some(self.peak_kernel.map_or(p, |k| k.max(p)));
        }
        let now = r.mem_now.or_else(|| r.procs.as_ref().map(|ps| ps.iter().map(|p| p.rss_bytes).sum()));
        if let Some(m) = now {
            self.peak_sampled = Some(self.peak_sampled.map_or(m, |k| k.max(m)));
        }
        if let Some(w) = r.mem_working {
            self.peak_working = Some(self.peak_working.map_or(w, |k| k.max(w)));
            self.working_samples = self.working_samples.saturating_add(1);
        }
        if let Some(u) = r.cpu_usec {
            self.cpu_usec = Some(u);
        }
        if let Some(ps) = &r.procs {
            for p in ps {
                let e = self.per_pid.entry(p.pid).or_insert(0);
                *e = (*e).max(p.cpu_ms);
            }
        }
        if let Some(total) = self.cpu_total_usec() {
            if let Some((prev, prev_ms)) = self.prev {
                let wall_ms = at_ms.saturating_sub(prev_ms).max(1);
                let used = total.saturating_sub(prev);
                // ≥ 1% of one CPU over the interval: busy.
                self.last_rate_permille = used / wall_ms;
                if used.saturating_mul(100) >= wall_ms.saturating_mul(1000) {
                    self.last_busy_ms = at_ms;
                }
                self.cpu_known = true;
                self.last_read_ms = at_ms;
            }
            self.prev = Some((total, at_ms));
        }
        if r.throttle.is_some() {
            self.throttle = r.throttle;
        }
        if r.oom_kills.is_some() {
            self.oom_kills = r.oom_kills;
        }
        self.series_point(at_ms, now, r);
        now
    }

    /// The reading after the job ended (its kernel peak and CPU total
    /// still count). Its working set doesn't: what's left at teardown is
    /// no sample of what the job used while it ran.
    pub fn fold_last(&mut self, at_ms: u64, r: &Reading) -> Option<u64> {
        self.fold(at_ms, &Reading { mem_working: None, ..r.clone() })
    }

    /// O2: a point when the series' spacing has passed since the last one
    /// (the first reading only sets the CPU baseline).
    fn series_point(&mut self, at_ms: u64, mem: Option<u64>, r: &Reading) {
        let total = self.cpu_total_usec();
        let due = match self.series_prev {
            None => {
                self.series_prev = Some((total.unwrap_or(0), at_ms));
                return;
            }
            Some((_, prev_ms)) => at_ms >= prev_ms + u64::from(self.series_every) * 1000,
        };
        if !due {
            return;
        }
        let (prev_total, prev_ms) = self.series_prev.unwrap_or_default();
        let wall_ms = at_ms.saturating_sub(prev_ms).max(1);
        // µs of CPU per ms of wall = thousandths of a core.
        let cpu_milli = total.map(|t| t.saturating_sub(prev_total) / wall_ms).unwrap_or(0);
        self.series.push(StatPoint {
            t: (at_ms / 1000).min(u64::from(u32::MAX)) as u32,
            cpu_milli: cpu_milli.min(u64::from(u32::MAX)) as u32,
            mem_bytes: mem.unwrap_or(0),
            io_read: r.io.map(|(rd, _)| rd),
            io_write: r.io.map(|(_, wr)| wr),
            load1_milli: r.load1_milli.unwrap_or(0).min(u64::from(u32::MAX)) as u32,
        });
        self.series_prev = Some((total.unwrap_or(prev_total), at_ms));
        if self.series.len() >= SERIES_KEEP {
            self.series = self.series.iter().step_by(2).cloned().collect();
            self.series_every = self.series_every.saturating_mul(2);
        }
    }

    /// O2: the job's series and counters for `Outputs.stats` (within the
    /// result's caps), or `None` when nothing was read.
    pub fn stats(&self) -> Option<JobStats> {
        if self.series.is_empty() && self.throttle.is_none() && self.oom_kills.is_none() {
            return None;
        }
        Some(
            JobStats {
                every_secs: self.series_every,
                points: self.series.clone(),
                nr_throttled: self.throttle.map(|t| t.0),
                throttled_usec: self.throttle.map(|t| t.1),
                oom_events: self.oom_kills,
            }
            .downsampled(),
        )
    }

    /// How long the job has been idle, for the stall rule and its warning.
    /// CPU known: from its last busy reading to the last reading (a stretch
    /// no reading covered counts as nothing). Not known yet while a CPU
    /// source hasn't had its two readings: 0 (the watch waits for them).
    /// Unreadable: `quiet_ms` (silence alone).
    pub fn idle_ms(&self, quiet_ms: u64) -> u64 {
        if self.cpu_known {
            self.last_read_ms.saturating_sub(self.last_busy_ms)
        } else if self.source != Source::None && self.reads < 2 {
            0
        } else {
            quiet_ms
        }
    }

    /// Stalled: silent for `stall_ms` and (when CPU is known) idle as long.
    pub fn stalled(&self, quiet_ms: u64, stall_ms: u64) -> bool {
        silent_and_idle(quiet_ms, self.idle_ms(quiet_ms), stall_ms)
    }

    /// The job's resources (CE-14).
    pub fn resources(&self, mem_limit: Option<u64>) -> JobResources {
        let (peak, msrc) = match (self.peak_kernel, self.peak_sampled) {
            (Some(k), s) => (Some(k.max(s.unwrap_or(0))), mem_source::MEMORY_PEAK),
            (None, Some(s)) if self.cgroup => (Some(s), mem_source::CGROUP_SAMPLED),
            (None, Some(s)) => (Some(s), mem_source::RSS_SAMPLED),
            (None, None) => (None, mem_source::NONE),
        };
        let cpu = self.cpu_total_usec().map(|u| u / 1000);
        let csrc = match cpu {
            None => cpu_source::NONE,
            Some(_) if self.cgroup => cpu_source::CPU_STAT,
            Some(_) => cpu_source::PS_SAMPLED,
        };
        // The working set only from a cgroup (a process tree's RSS has no
        // page cache in it: `peak_mem_bytes` is already that), and only
        // after enough live readings to have seen the job's peak.
        let enough = self.cgroup && self.working_samples >= crate::memwatch::MIN_WORKING_SAMPLES;
        let (working, samples) = if enough { (self.peak_working, Some(self.working_samples)) } else { (None, None) };
        JobResources { peak_mem_bytes: peak, mem_source: msrc.into(), cpu_ms: cpu, cpu_source: csrc.into(), mem_limit_bytes: mem_limit, gpu: None, peak_working_bytes: working, working_samples: samples }
    }
}

// ── GPU use (GPU jobs S4) ─────────────────────────────────────────────

/// One reading of a GPU's sysfs counters (each `None` where the driver
/// has no such file).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GpuReading {
    pub busy_pct: Option<u32>,
    pub vram_used: Option<u64>,
    pub gtt_used: Option<u64>,
}

/// The GPU at `pci` under `sys` now.
pub fn read_gpu(sys: &Path, pci: &str) -> GpuReading {
    if !crate::gpu::valid_pci(pci) {
        return GpuReading::default();
    }
    let dev = sys.join("bus/pci/devices").join(pci);
    let n = |f: &str| std::fs::read_to_string(dev.join(f)).ok().and_then(|s| s.trim().parse::<u64>().ok());
    GpuReading { busy_pct: n("gpu_busy_percent").map(|b| b.min(100) as u32), vram_used: n("mem_info_vram_used"), gtt_used: n("mem_info_gtt_used") }
}

/// Folds a GPU job's readings: busy average and max, memory peaks over
/// the start (the whole device).
#[derive(Debug, Clone)]
pub struct GpuWatch {
    pub pci: String,
    start: GpuReading,
    busy_sum: u64,
    busy_n: u32,
    busy_max: Option<u32>,
    vram_max: Option<u64>,
    gtt_max: Option<u64>,
    samples: u32,
}

impl GpuWatch {
    /// `start`: the reading just before the job's command ran.
    pub fn new(pci: &str, start: GpuReading) -> Self {
        Self { pci: pci.to_string(), start, busy_sum: 0, busy_n: 0, busy_max: None, vram_max: None, gtt_max: None, samples: 0 }
    }

    pub fn fold(&mut self, r: &GpuReading) {
        self.samples += 1;
        if let Some(b) = r.busy_pct {
            self.busy_sum += u64::from(b);
            self.busy_n += 1;
            self.busy_max = Some(self.busy_max.map_or(b, |m| m.max(b)));
        }
        if let Some(v) = r.vram_used {
            self.vram_max = Some(self.vram_max.map_or(v, |m| m.max(v)));
        }
        if let Some(g) = r.gtt_used {
            self.gtt_max = Some(self.gtt_max.map_or(g, |m| m.max(g)));
        }
    }

    /// What the job's GPU did (`model` from the node's facts).
    pub fn usage(&self, model: &str) -> k2_node_proto::results::GpuUse {
        let over = |max: Option<u64>, start: Option<u64>| max.map(|m| m.saturating_sub(start.unwrap_or(0)));
        k2_node_proto::results::GpuUse {
            model: if model.is_empty() { self.pci.clone() } else { model.to_string() },
            pci: self.pci.clone(),
            busy_avg_pct: (self.busy_n > 0).then(|| ((self.busy_sum + u64::from(self.busy_n) / 2) / u64::from(self.busy_n)) as u32),
            busy_max_pct: self.busy_max,
            vram_peak_bytes: over(self.vram_max, self.start.vram_used),
            gtt_peak_bytes: over(self.gtt_max, self.start.gtt_used),
            samples: self.samples,
            source: k2_node_proto::results::gpu_source::SYSFS_DEVICE.into(),
            job_mem_peak_bytes: None,
            mem_limit_bytes: None,
        }
    }
}

/// GPU jobs S6: a GPU job's **own** GPU memory (root's `gpu_usage`, the
/// DRM fdinfo of its unit's processes) against its budget (`--gpu-mem`,
/// or the default on a unified device). The node stops the job once a
/// reading is over the budget by more than 10% (`failed/gpu_mem_cap`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuMemWatch {
    pub cap: u64,
    pub peak: Option<u64>,
    pub samples: u32,
}

impl GpuMemWatch {
    pub fn new(cap: u64) -> Self {
        Self { cap, peak: None, samples: 0 }
    }

    /// One reading. `Some(detail)`: over the budget; stop the job.
    pub fn fold(&mut self, u: &k2_node_proto::gpu::GpuMemUsage) -> Option<String> {
        self.samples += 1;
        self.peak = Some(self.peak.map_or(u.bytes, |p| p.max(u.bytes)));
        k2_node_proto::gpu::over_cap(self.cap, u.bytes).then(|| k2_node_proto::gpu::gpu_mem_cap_detail(self.cap, u.bytes))
    }

    /// Into the footer's GPU use (a peak only when one was read).
    pub fn fill(&self, g: &mut k2_node_proto::results::GpuUse) {
        g.job_mem_peak_bytes = self.peak;
        g.mem_limit_bytes = Some(self.cap);
    }
}

/// The footer line: `GPU AMD Radeon Test APU: busy avg 37% (max 98%), VRAM
/// +0.5G, GTT +3.2G (the whole device, the host's own use included)`.
pub fn gpu_line(g: &k2_node_proto::results::GpuUse) -> String {
    let mut parts = Vec::new();
    match (g.busy_avg_pct, g.busy_max_pct) {
        (Some(a), Some(m)) => parts.push(format!("busy avg {a}% (max {m}%)")),
        _ => parts.push("busy % not reported by this driver".into()),
    }
    if let Some(v) = g.vram_peak_bytes {
        parts.push(format!("VRAM +{}", gib(v)));
    }
    if let Some(t) = g.gtt_peak_bytes {
        parts.push(format!("GTT +{}", gib(t)));
    }
    let mut line = format!("GPU {}: {} (the whole device over {} sample(s), the host's own use included)", g.model, parts.join(", "), g.samples);
    // S6: the job's own GPU memory, against its budget.
    match (g.job_mem_peak_bytes, g.mem_limit_bytes) {
        (Some(p), Some(c)) => line.push_str(&format!("; this job's own GPU memory: peak {} of --gpu-mem {}", gib(p), gib(c))),
        (None, Some(c)) => line.push_str(&format!("; this job's own GPU memory: not read (--gpu-mem {})", gib(c))),
        _ => {}
    }
    line
}

// ── host stamp (CE-19) ────────────────────────────────────────────────

/// The 1-minute load × 1000.
pub fn load1_milli() -> u64 {
    let mut l = [0f64; 3];
    let n = unsafe { libc::getloadavg(l.as_mut_ptr(), 3) };
    if n < 1 || !l[0].is_finite() || l[0] < 0.0 {
        return 0;
    }
    (l[0] * 1000.0).round() as u64
}

/// `/proc/stat`'s `cpu` line → (steal, total) jiffies.
pub fn parse_proc_stat(text: &str) -> Option<(u64, u64)> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line.split_whitespace().skip(1).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if v.len() < 8 {
        return None;
    }
    // user nice system idle iowait irq softirq steal [guest guest_nice]:
    // guest time is already in user/nice.
    let total: u64 = v.iter().take(8).sum();
    Some((v[7], total))
}

/// Steal over `window`, tenths of a percent (Linux; `None` elsewhere).
/// Blocking: sleeps `window`.
pub fn steal_permille(window: Duration) -> Option<u32> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let read = || std::fs::read_to_string("/proc/stat").ok().and_then(|t| parse_proc_stat(&t));
    let a = read()?;
    std::thread::sleep(window);
    let b = read()?;
    steal_between(a, b)
}

/// Steal between two `/proc/stat` readings, tenths of a percent.
pub fn steal_between(a: (u64, u64), b: (u64, u64)) -> Option<u32> {
    let total = b.1.checked_sub(a.1)?;
    let steal = b.0.checked_sub(a.0)?;
    if total == 0 {
        return Some(0);
    }
    Some(((steal * 1000) / total).min(1000) as u32)
}

/// What else a host stamp looks at (GPU jobs S2): a foreign lock held,
/// and the job's GPU (its PCI address) for `gpu_busy_percent`. Before the
/// spawn a GPU job's GPU isn't leased yet: every GPU it may get, and the
/// stamp takes the busiest (as `--exclusive --gpu`'s wait does).
#[derive(Debug, Clone, Default)]
pub struct HostExtra {
    pub foreign_lock: bool,
    pub gpu_pcis: Vec<String>,
}

/// The host now, without the steal window (doesn't block): load, other K2
/// jobs, a foreign lock, the GPU, and the quiet verdict they give. The
/// start stamp is this, taken right before the spawn, so the job's
/// `K2_QUIET_HOST` and its "host at start" line are one reading.
pub fn host_now(at: i64, cpus: u32, other_jobs: u32, extra: &HostExtra) -> HostSample {
    let sysfs = Path::new(crate::gpu::SYS);
    let gpu = extra.gpu_pcis.iter().filter_map(|p| gpu_busy_pct(sysfs, p)).max();
    let load = load1_milli();
    let quiet = k2_node_proto::results::quiet_why(PRODUCT_NAME, load, cpus, other_jobs, extra.foreign_lock, gpu).is_none();
    HostSample { at, load1_milli: load, cpus, steal_permille: None, other_jobs, foreign_lock: extra.foreign_lock, gpu_busy_pct: gpu, quiet: Some(quiet) }
}

/// One host stamp (blocking: the steal window, then [`host_now`]).
pub fn host_sample(at: i64, cpus: u32, other_jobs: u32, extra: &HostExtra, window: Duration) -> HostSample {
    let steal = steal_permille(window);
    HostSample { steal_permille: steal, ..host_now(at, cpus, other_jobs, extra) }
}

/// A stamp's quiet-host verdict: `Ok` quiet, `Err(why)` not, `None` for a
/// stamp without one (an older node's). The one source for both the log
/// line ([`host_line`]) and the job's env ([`quiet_env`]).
pub fn quiet_verdict(h: &HostSample) -> Option<Result<(), String>> {
    h.quiet?;
    match k2_node_proto::results::quiet_why(PRODUCT_NAME, h.load1_milli, h.cpus, h.other_jobs, h.foreign_lock, h.gpu_busy_pct) {
        None => Some(Ok(())),
        Some(why) => Some(Err(why)),
    }
}

/// The job's env from its start stamp: `K2_QUIET_HOST=yes|no`, and when
/// `no`, `K2_QUIET_HOST_WHY` (the same reason text as the log line).
pub fn quiet_env(h: &HostSample) -> Vec<(String, String)> {
    use k2_node_proto::env::{ENV_QUIET_HOST, ENV_QUIET_HOST_WHY};
    match quiet_verdict(h) {
        None => Vec::new(),
        Some(Ok(())) => vec![(ENV_QUIET_HOST.into(), "yes".into())],
        Some(Err(why)) => vec![(ENV_QUIET_HOST.into(), "no".into()), (ENV_QUIET_HOST_WHY.into(), why)],
    }
}

/// The log line: `host at start: load 2.31 on 16 CPUs, steal 0.4%, 2 other
/// K2 jobs, quiet host: no (2 other K2 jobs)`. A GPU job's line also says
/// how busy its GPU was (the whole device).
pub fn host_line(when: &str, h: &HostSample) -> String {
    let steal = h.steal_permille.map(|s| format!(", steal {}.{}%", s / 10, s % 10)).unwrap_or_default();
    let others = match h.other_jobs {
        0 => concat!("no other ", product_name!(), " job").to_string(),
        1 => concat!("1 other ", product_name!(), " job").to_string(),
        n => format!("{n} other {PRODUCT_NAME} jobs"),
    };
    let gpu = h.gpu_busy_pct.map(|b| format!(", GPU {b}% busy")).unwrap_or_default();
    let quiet = match quiet_verdict(h) {
        None => String::new(),
        Some(Ok(())) => ", quiet host: yes".into(),
        Some(Err(w)) => format!(", quiet host: no ({w})"),
    };
    format!("host at {when}: load {}.{:02} on {} CPUs{steal}, {others}{gpu}{quiet}", h.load1_milli / 1000, (h.load1_milli % 1000) / 10, h.cpus)
}

/// `gpu_busy_percent` of the GPU at `pci` under `sys` (amdgpu reports it;
/// Intel's i915/xe don't: `None`).
pub fn gpu_busy_pct(sys: &Path, pci: &str) -> Option<u32> {
    if !crate::gpu::valid_pci(pci) {
        return None;
    }
    std::fs::read_to_string(sys.join("bus/pci/devices").join(pci).join("gpu_busy_percent")).ok()?.trim().parse().ok()
}

/// How long `--exclusive --gpu` waits for a quiet host before it starts
/// anyway (GPU jobs S2).
pub const QUIET_WAIT: Duration = Duration::from_secs(300);
/// How often it looks.
pub const QUIET_POLL: Duration = Duration::from_secs(5);

/// The outcome of [`wait_quiet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuietWait {
    /// Why it still wasn't quiet at the end (`None`: it was).
    pub not_quiet: Option<String>,
    /// How long it waited.
    pub waited: Duration,
}

/// `--exclusive --gpu` (GPU jobs S2): wait up to `max` for the load under
/// 0.25 × `cpus` and every GPU under 5% busy, looking every `poll`. Never
/// a hang: at `max` it returns why the host still isn't quiet. `read`
/// gives (load1 × 1000, the GPUs' busy percents); other K2 jobs and locks
/// aren't asked here (an exclusive job already has the node to itself).
pub async fn wait_quiet(mut read: impl FnMut() -> (u64, Vec<u32>), cpus: u32, max: Duration, poll: Duration) -> QuietWait {
    let t0 = tokio::time::Instant::now();
    loop {
        let (load, gpus) = read();
        let busiest = gpus.iter().copied().max();
        let why = k2_node_proto::results::quiet_why(PRODUCT_NAME, load, cpus, 0, false, busiest);
        let waited = t0.elapsed();
        if why.is_none() || waited >= max {
            return QuietWait { not_quiet: why, waited };
        }
        tokio::time::sleep(poll.min(max.saturating_sub(waited)).max(Duration::from_millis(1))).await;
    }
}

/// `25.3G` for the mem_cap and log lines.
pub fn gib(bytes: u64) -> String {
    format!("{:.1}G", bytes as f64 / (1u64 << 30) as f64)
}

/// The job log's `used:` memory words: `peak memory 18.2G (memory.peak,
/// working set 3.4G)`; the working set only when the node read one.
pub fn peak_words(r: &JobResources) -> String {
    match (r.peak_mem_bytes, r.peak_working_bytes) {
        (Some(p), Some(w)) => format!("peak memory {} ({}, working set {})", gib(p), r.mem_source, gib(w)),
        (Some(p), None) => format!("peak memory {} ({})", gib(p), r.mem_source),
        (None, _) => "peak memory unknown".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host line's text in the brand's words: `other K2 job(s)` names
    /// the product (`K5` in brand k5).
    fn ours(s: &str) -> String {
        s.replace(" K2 job", &format!(" {PRODUCT_NAME} job"))
    }

    #[test]
    fn cpu_times_parse_with_and_without_hundredths() {
        assert_eq!(parse_cpu_time_ms("0:00.03"), Some(30));
        assert_eq!(parse_cpu_time_ms("1:02.5"), Some(62_500));
        assert_eq!(parse_cpu_time_ms("01:02:03"), Some(3_723_000));
        assert_eq!(parse_cpu_time_ms("2-00:00:01"), Some(172_801_000));
        assert_eq!(parse_cpu_time_ms("x"), None);
        let ps = "  10   10  2048 0:01.50\n  11   10  1024 0:00.25\n  12   99  4096 9:00.00\n junk\n";
        let g = parse_ps_group(ps, 10);
        assert_eq!(g, vec![ProcUse { pid: 10, rss_bytes: 2048 * 1024, cpu_ms: 1500 }, ProcUse { pid: 11, rss_bytes: 1024 * 1024, cpu_ms: 250 }]);
        assert_eq!(parse_cpu_stat("usage_usec 123456\nuser_usec 1\n"), Some(123_456));
        let stat = "4242 (my (odd) cmd) S 1 4240 4240 0 -1 4194304 10 0 0 0 150 50 7 3 20 0 1 0 100 1000000 256 18446744073709551615";
        assert_eq!(parse_proc_pid_stat(stat), Some((4240, 200, 256)));
        assert_eq!(parse_proc_pid_stat("garbage"), None);
        assert_eq!(parse_cpu_stat("nothing\n"), None);
    }

    /// GH#98: the job's tree is its group, its session (a `setpgid`
    /// escape) and their descendants (a `setsid` escape under a member),
    /// never a process that double-forked to init/launchd or anyone else's.
    #[test]
    fn the_job_tree_is_its_group_its_session_and_their_descendants() {
        let r = |pid, ppid, pgid, sid| TreeRow { pid, ppid, pgid, sid };
        let rows = [
            r(1, 0, 1, 1),        // init / launchd
            r(500, 1, 500, 500),  // the node
            r(100, 500, 100, 100), // the job's leader (its own session and group)
            r(101, 100, 100, 100), // cargo
            r(102, 101, 102, 100), // setpgid: left the group, still in the session
            r(103, 102, 103, 103), // setsid under 102: left both, still a descendant
            r(104, 103, 104, 104), // its child
            r(105, 1, 105, 105),   // a daemon that double-forked to launchd (sccache)
            r(200, 500, 200, 200), // another job
            r(201, 200, 200, 200),
        ];
        assert_eq!(tree_pids(&rows, 100), vec![100, 101, 102, 103, 104]);
        assert_eq!(tree_pids(&rows, 200), vec![200, 201]);
        assert_eq!(tree_pids(&rows, 1), Vec::<i32>::new(), "never init's group");
        assert_eq!(tree_pids(&rows, 0), Vec::<i32>::new());
        // The leader gone: the rest of its group and session still count.
        let orphaned: Vec<TreeRow> = rows.iter().copied().filter(|x| x.pid != 100).collect();
        assert_eq!(tree_pids(&orphaned, 100), vec![101, 102, 103, 104]);
    }

    /// GH#98: one process of the tree that can't be read makes the whole
    /// reading `None` (the caller falls back), never a partial sum; one
    /// that ended since the table was read is left out.
    #[test]
    fn a_tree_reading_is_never_partial() {
        let u = |pid| ProcUse { pid, rss_bytes: 1 << 30, cpu_ms: 10 };
        let all = tree_usage(&[1, 2, 3], |pid| TreeRead::Use(u(pid))).expect("all read");
        assert_eq!(all.iter().map(|p| p.rss_bytes).sum::<u64>(), 3 << 30);
        let gone = tree_usage(&[1, 2, 3], |pid| if pid == 2 { TreeRead::Gone } else { TreeRead::Use(u(pid)) }).expect("one ended");
        assert_eq!(gone.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![1, 3]);
        assert_eq!(tree_usage(&[1, 2, 3], |pid| if pid == 3 { TreeRead::Unreadable } else { TreeRead::Use(u(pid)) }), None, "no partial list");
        assert_eq!(tree_usage(&[], |_| TreeRead::Unreadable), Some(vec![]));
    }

    /// The live job for [`a_live_job_tree_is_summed_across_its_escapes`]
    /// (perl is on every macOS and in Debian/Ubuntu's essential set): a
    /// child that leaves the group (`setpgid`, still in the session) and
    /// holds 300 MB, while the leader holds 200 MB; both wait 60 s at most.
    const TREE_JOB: &str = "if (fork() == 0) { setpgrp(0, 0); my $y = 'b' x (300 << 20); sleep 60; exit 0 } my $x = 'a' x (200 << 20); sleep 60;";

    /// GH#98, live: a job (its own session and group) of 200 MB with a
    /// child of 300 MB that left the group (`setpgid`) reads as at least
    /// ~450 MB through the node's sampler: the whole tree, not the leader's
    /// group alone. Linux reads `/proc`; macOS libproc's phys_footprint.
    #[test]
    fn a_live_job_tree_is_summed_across_its_escapes() {
        use std::os::unix::process::CommandExt;
        let mut leader = std::process::Command::new("perl");
        leader.args(["-e", TREE_JOB]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // SAFETY: setsid between fork and exec (async-signal-safe).
        unsafe {
            leader.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        let mut leader = leader.spawn().expect("spawn the job leader");
        let pgid = leader.id() as i32;
        let want: u64 = 450 << 20;
        let t0 = std::time::Instant::now();
        let (mut best, mut seen) = (0u64, Vec::new());
        while t0.elapsed() < Duration::from_secs(30) {
            if let Some(ps) = ps_group(pgid) {
                let sum: u64 = ps.iter().map(|p| p.rss_bytes).sum();
                if sum > best {
                    best = sum;
                    seen = ps.iter().map(|p| p.pid).collect();
                }
                if sum >= want && ps.len() >= 2 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        // Both helpers go, the escaped one by its pid (its own group).
        for pid in &seen {
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        let _ = leader.kill();
        let _ = leader.wait();
        assert!(seen.len() >= 2, "the escaped child is in the tree: pids {seen:?}");
        assert!(best >= want, "the tree read {} MB, want at least {} MB (pids {seen:?})", best >> 20, want >> 20);
    }

    fn cg(at_cpu_usec: u64, mem: u64, peak: Option<u64>) -> Reading {
        Reading { mem_peak: peak, mem_now: Some(mem), cpu_usec: Some(at_cpu_usec), procs: None, cgroup: true, ..Default::default() }
    }

    /// O2: the counters' file formats.
    #[test]
    fn io_and_throttle_counters_parse() {
        let io = "8:0 rbytes=1048576 wbytes=4096 rios=10 wios=1 dbytes=0 dios=0\n259:0 rbytes=1024 wbytes=2048 rios=1 wios=1 dbytes=0 dios=0\n";
        assert_eq!(parse_io_stat(io), (1_049_600, 6_144));
        assert_eq!(parse_io_stat(""), (0, 0), "no IO yet");
        let cpu = "usage_usec 9000000\nuser_usec 8000000\nsystem_usec 1000000\nnr_periods 500\nnr_throttled 170\nthrottled_usec 4250000\n";
        assert_eq!(parse_cpu_throttle(cpu), Some((170, 4_250_000)));
        assert_eq!(parse_cpu_throttle("usage_usec 1\n"), None, "no CPU controller: no counters");
        // A cgroup dir on disk, read the way the sampler does.
        let d = crate::util::temp_dir("cg-o2");
        std::fs::write(d.join("cpu.stat"), cpu).unwrap();
        std::fs::write(d.join("io.stat"), io).unwrap();
        std::fs::write(d.join("memory.current"), "1048576\n").unwrap();
        std::fs::write(d.join("memory.events"), "low 0\nhigh 0\nmax 2\noom 1\noom_kill 1\n").unwrap();
        let r = read_cgroup(&d);
        assert_eq!((r.cpu_usec, r.io, r.throttle, r.oom_kills, r.mem_now), (Some(9_000_000), Some((1_049_600, 6_144)), Some((170, 4_250_000)), Some(1), Some(1 << 20)));
    }

    /// O2 (§4.5.1): one point every 5 s (CPU over the interval in
    /// thousandths of a core, memory, cumulative IO, load), the counters'
    /// latest values, and the caps.
    #[test]
    fn the_series_keeps_a_point_every_five_seconds() {
        let mut w = ResWatch::new(Source::Cgroup("/x".into()));
        let rd = |cpu: u64, mem: u64, io: u64, thr: u64| Reading {
            io: Some((io, io / 2)),
            throttle: Some((thr, thr * 100_000)),
            oom_kills: Some(0),
            load1_milli: Some(2_500),
            ..cg(cpu, mem, None)
        };
        // A reading every second for 12 s, using 2 cores.
        for s in 0..=12u64 {
            w.fold(s * 1000, &rd(s * 2_000_000, (s + 1) << 20, s << 20, s));
        }
        let st = w.stats().expect("a series");
        assert_eq!(st.every_secs, 5);
        assert_eq!(st.points.iter().map(|p| p.t).collect::<Vec<_>>(), vec![5, 10], "the first reading is the baseline");
        let p = &st.points[0];
        assert_eq!((p.cpu_milli, p.mem_bytes, p.io_read, p.io_write, p.load1_milli), (2000, 6 << 20, Some(5 << 20), Some(5 << 19), 2500));
        assert_eq!((st.nr_throttled, st.throttled_usec, st.oom_events), (Some(12), Some(1_200_000), Some(0)), "the latest counters");
        // macOS: a process group, no IO, no counters.
        let mut g = ResWatch::new(Source::Group(10));
        for s in 0..=5u64 {
            g.fold(s * 1000, &Reading { procs: Some(vec![ProcUse { pid: 10, rss_bytes: 4096, cpu_ms: s * 500 }]), load1_milli: Some(1000), ..Default::default() });
        }
        let gs = g.stats().expect("a series");
        assert_eq!((gs.points.len(), gs.points[0].cpu_milli, gs.points[0].io_read, gs.nr_throttled, gs.oom_events), (1, 500, None, None, None));
        assert_eq!(ResWatch::new(Source::None).stats(), None, "nothing read: no stats");
        // A long job: the series halves itself, then the result fits its caps.
        let mut long = ResWatch::new(Source::Cgroup("/x".into()));
        for s in 0..=(5 * 3000u64) {
            long.fold(s * 1000, &cg(s * 1_000_000, 1 << 20, None));
        }
        assert!(long.series.len() < SERIES_KEEP);
        let ls = long.stats().unwrap();
        assert!(ls.points.len() <= STATS_MAX_POINTS && ls.every_secs >= 10, "{} points every {} s", ls.points.len(), ls.every_secs);
        assert!(serde_json::to_vec(&ls).unwrap().len() <= k2_node_proto::gens::STATS_MAX_BYTES);
    }

    /// D4: silent and busy is not stalled; silent and idle is; unknown
    /// CPU keeps today's output-only rule.
    #[test]
    fn the_stall_rule_needs_silence_and_idleness() {
        let mut w = ResWatch::new(Source::Cgroup("/x".into()));
        assert!(!w.stalled(5_000, 1_000), "a CPU source not read twice yet: the watch waits for it");
        // Busy: 900 ms of CPU per second.
        w.fold(0, &cg(0, 10, None));
        assert!(!w.stalled(5_000, 1_000), "one reading is only the baseline");
        w.fold(1_000, &cg(900_000, 10, None));
        w.fold(2_000, &cg(1_800_000, 10, None));
        assert!(w.cpu_known);
        assert_eq!(w.last_busy_ms, 2_000);
        assert_eq!(w.last_rate_permille, 900);
        assert!(!w.stalled(2_000, 1_000), "busy within the window");
        // Idle from here: 0.5% of a CPU is under the 1% bar.
        w.fold(3_000, &cg(1_805_000, 10, None));
        w.fold(4_000, &cg(1_810_000, 10, None));
        assert_eq!(w.last_busy_ms, 2_000);
        assert!(w.stalled(4_000, 2_000), "silent and idle for the window");
        assert!(!w.stalled(1_500, 2_000), "it printed recently");
        assert!(silent_and_idle(30, 30, 30) && !silent_and_idle(29, 30, 30) && !silent_and_idle(30, 29, 30));
        // A source that never says the CPU: silence alone (the old rule).
        let mut blind = ResWatch::new(Source::Group(10));
        assert!(!blind.stalled(5_000, 1_000));
        blind.fold(0, &Reading { mem_now: Some(1), ..Default::default() });
        blind.fold(250, &Reading { mem_now: Some(1), ..Default::default() });
        assert!(!blind.cpu_known && blind.stalled(5_000, 1_000) && blind.idle_ms(5_000) == 5_000);
        assert!(ResWatch::new(Source::None).stalled(5_000, 1_000), "nothing to read: silence alone");
    }

    /// A busy job on a loaded host is never stalled by the CPU rule:
    /// readings are cumulative counters, so CPU a slow or missed reading
    /// didn't see lands in the next one; idleness is what the readings saw,
    /// so a reader (or node) that lags longer than the window makes no job
    /// idle; and one busy reading anywhere in the window resets it.
    #[test]
    fn a_starved_but_busy_job_is_not_stalled() {
        let stall = 30 * 60 * 1000;
        // Starved: 15 ms of CPU every 10 min, readings every second, for 2 h.
        let mut w = ResWatch::new(Source::Cgroup("/x".into()));
        let mut cpu = 0u64;
        for s in 0..=7_200u64 {
            if s % 600 == 0 {
                cpu += 15_000;
            }
            w.fold(s * 1000, &cg(cpu, 10, None));
            assert!(!w.stalled(s * 1000, stall), "busy once every 10 min is not idle for 30: at {s} s");
        }
        // The reader lags 40 min between two readings: the CPU it missed
        // is in the next reading, and the gap itself is not idleness.
        let mut lag = ResWatch::new(Source::Group(10));
        let ps = |ms: u64| Reading { procs: Some(vec![ProcUse { pid: 10, rss_bytes: 1, cpu_ms: ms }]), ..Default::default() };
        lag.fold(0, &ps(0));
        lag.fold(1_000, &ps(1_000));
        assert!(!lag.stalled(2_400_000, stall), "no reading for 40 min: nothing seen idle");
        lag.fold(2_401_000, &ps(2_000_000));
        assert!(!lag.stalled(2_401_000, stall), "the late reading has the CPU of the gap");
        // A failed reading (no CPU in it) keeps the total: what the job
        // used meanwhile counts at the next good reading.
        lag.fold(2_402_000, &Reading::default());
        lag.fold(2_403_000, &ps(2_000_100));
        assert_eq!(lag.last_busy_ms, 2_403_000);
        // Idle for real: stalled once the readings span the window.
        let mut hung = ResWatch::new(Source::Cgroup("/x".into()));
        for s in 0..=1_800u64 {
            hung.fold(s * 1000, &cg(5_000, 10, None));
        }
        assert!(hung.stalled(1_800_000, stall), "{}", hung.idle_ms(1_800_000));
    }

    /// CE-14: the kernel's peak wins; else the highest sample, named by
    /// how it was read; ps CPU never drops when a process exits.
    #[test]
    fn resources_report_peak_and_cpu_with_their_source() {
        let mut w = ResWatch::new(Source::Cgroup("/x".into()));
        w.fold(0, &cg(1_000, 5 << 20, Some(7 << 20)));
        w.fold(1_000, &cg(2_501_000, 3 << 20, Some(9 << 20)));
        let r = w.resources(Some(1 << 30));
        assert_eq!((r.peak_mem_bytes, r.mem_source.as_str(), r.cpu_ms, r.cpu_source.as_str()), (Some(9 << 20), "memory.peak", Some(2_501), "cpu.stat"));
        assert_eq!(r.mem_limit_bytes, Some(1 << 30));
        let mut old = ResWatch::new(Source::Cgroup("/x".into()));
        old.fold(0, &cg(0, 4 << 20, None));
        old.fold(1, &cg(0, 6 << 20, None));
        old.fold(2, &cg(0, 2 << 20, None));
        assert_eq!((old.resources(None).peak_mem_bytes, old.resources(None).mem_source.as_str()), (Some(6 << 20), "cgroup-sampled"));
        let mut g = ResWatch::new(Source::Group(10));
        let ps = |v: Vec<ProcUse>| Reading { procs: Some(v), ..Default::default() };
        g.fold(0, &ps(vec![ProcUse { pid: 10, rss_bytes: 100, cpu_ms: 10 }, ProcUse { pid: 11, rss_bytes: 300, cpu_ms: 500 }]));
        g.fold(1_000, &ps(vec![ProcUse { pid: 10, rss_bytes: 100, cpu_ms: 20 }]));
        let r = g.resources(None);
        assert_eq!((r.peak_mem_bytes, r.mem_source.as_str(), r.cpu_ms, r.cpu_source.as_str()), (Some(400), "rss-sampled", Some(520), "ps-sampled"));
        assert!(g.cpu_known && g.last_busy_ms == 1_000, "10 ms in 1 s is 1%: busy");
        let none = ResWatch::new(Source::None).resources(None);
        assert_eq!((none.peak_mem_bytes, none.mem_source.as_str(), none.cpu_ms, none.cpu_source.as_str()), (None, "none", None, "none"));
        assert_eq!((r.peak_working_bytes, none.peak_working_bytes), (None, None), "no working set off a cgroup");
    }

    /// 0.47.6: a cgroup's working set (`memory.stat`, no page cache) is
    /// kept beside `memory.peak`, its highest reading; the log names both.
    #[test]
    fn a_cgroup_reports_its_working_set_beside_its_peak() {
        let d = crate::util::temp_dir("jobstat-working");
        let stat = |anon: u64, file: u64| format!("anon {anon}\nfile {file}\nshmem 0\nslab_reclaimable {file}\nslab_unreclaimable 0\n");
        std::fs::write(d.join("memory.peak"), format!("{}\n", 20u64 << 30)).unwrap();
        std::fs::write(d.join("memory.current"), format!("{}\n", 19u64 << 30)).unwrap();
        std::fs::write(d.join("memory.stat"), stat(4 << 30, 15 << 30)).unwrap();
        let first = read_cgroup(&d);
        assert_eq!((first.mem_peak, first.mem_working), (Some(20 << 30), Some(4 << 30)));
        let mut w = ResWatch::new(Source::Cgroup(d.clone()));
        w.fold(0, &first);
        std::fs::write(d.join("memory.stat"), stat(3 << 30, 16 << 30)).unwrap();
        w.fold(1_000, &read_cgroup(&d));
        w.fold(2_000, &read_cgroup(&d));
        // Teardown: what's left after the job ended is no sample of it.
        std::fs::write(d.join("memory.stat"), stat(9 << 30, 0)).unwrap();
        w.fold_last(3_000, &read_cgroup(&d));
        let r = w.resources(Some(24 << 30));
        assert_eq!((r.peak_mem_bytes, r.peak_working_bytes, r.mem_source.as_str()), (Some(20 << 30), Some(4 << 30), "memory.peak"), "the highest live working set");
        assert_eq!(r.working_samples, Some(3));
        assert_eq!(peak_words(&r), "peak memory 20.0G (memory.peak, working set 4.0G)");
        // On the wire as an extra field; an older node's JSON has none.
        let j = serde_json::to_value(&r).unwrap();
        assert_eq!(j["peak_working_bytes"], 4u64 << 30);
        std::fs::remove_file(d.join("memory.stat")).unwrap();
        let mut old = ResWatch::new(Source::Cgroup(d.clone()));
        old.fold(0, &read_cgroup(&d));
        let r = old.resources(None);
        assert_eq!(r.peak_working_bytes, None, "no memory.stat: no working set");
        assert!(!serde_json::to_string(&r).unwrap().contains("peak_working_bytes"));
        assert_eq!(peak_words(&r), "peak memory 20.0G (memory.peak)");
    }

    /// 0.47.6 review: a working set read only at teardown (a job shorter
    /// than the reading tick, or an adopted job that had already ended),
    /// or from too few live readings, is not reported: its near-zero
    /// `anon` would shrink the next `--mem auto` below what the job used.
    /// The raw kernel peak still is.
    #[test]
    fn a_teardown_or_short_working_set_is_not_reported() {
        let cg = |anon: u64| Reading {
            mem_peak: Some(4 << 30),
            mem_now: Some(1 << 20),
            mem_working: Some(anon),
            cgroup: true,
            ..Default::default()
        };
        // Teardown only: the job ended before any live reading.
        let mut w = ResWatch::new(Source::Cgroup("/x".into()));
        w.fold_last(400, &cg(2 << 20));
        let r = w.resources(Some(8 << 30));
        assert_eq!((r.peak_mem_bytes, r.peak_working_bytes, r.working_samples), (Some(4 << 30), None, None), "{r:?}");
        // A sub-interval job: one live reading at its start, then teardown.
        let mut w = ResWatch::new(Source::Cgroup("/x".into()));
        w.fold(0, &cg(1 << 20));
        w.fold(1_000, &cg(3 << 30));
        w.fold_last(1_200, &cg(1 << 20));
        assert_eq!(w.resources(None).peak_working_bytes, None, "two live readings are not enough");
        // A third live reading: reported.
        w.fold(1_100, &cg(2 << 30));
        let r = w.resources(None);
        assert_eq!((r.peak_working_bytes, r.working_samples), (Some(3 << 30), Some(3)));
        assert_eq!(serde_json::to_value(&r).unwrap()["working_samples"], 3);
    }

    /// The group reader sees a real busy group (this process's own: its
    /// CPU grows while it spins, its RSS is above zero). Spins until the
    /// reader sees 100 ms more CPU (a loaded node gives less CPU than wall
    /// time), at most 20 s of wall time.
    #[test]
    fn the_group_reader_sees_this_process() {
        let me = unsafe { libc::getpgrp() };
        let pid = std::process::id() as i32;
        let read = || ps_group(me).expect("readable").into_iter().find(|p| p.pid == pid).expect("this process is in its group");
        let first = read();
        assert!(first.rss_bytes > 0, "{first:?}");
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut now = first;
        while now.cpu_ms < first.cpu_ms + 100 && std::time::Instant::now() < deadline {
            let spin = std::time::Instant::now();
            while spin.elapsed() < Duration::from_millis(50) {
                std::hint::black_box(0u64);
            }
            now = read();
        }
        assert!(now.cpu_ms >= first.cpu_ms + 100, "the reader saw this process's CPU grow: {first:?} → {now:?}");
    }

    #[test]
    fn host_stamp_parts() {
        let a = parse_proc_stat("cpu  100 0 50 800 10 0 0 40 0 0\ncpu0 1 2 3\n").unwrap();
        assert_eq!(a, (40, 1000));
        assert_eq!(steal_between(a, (60, 1200)), Some(100), "20 of 200 jiffies = 10.0%");
        assert_eq!(steal_between(a, a), Some(0));
        assert_eq!(steal_between((5, 10), (1, 20)), None);
        assert_eq!(parse_proc_stat("cpu 1 2\n"), None);
        let h = HostSample { at: 1, load1_milli: 2_314, cpus: 16, steal_permille: Some(4), other_jobs: 2, ..Default::default() };
        assert_eq!(host_line("start", &h), ours("host at start: load 2.31 on 16 CPUs, steal 0.4%, 2 other K2 jobs"), "an older node's stamp (no quiet field)");
        let mac = HostSample { steal_permille: None, other_jobs: 0, ..h.clone() };
        assert_eq!(host_line("end", &mac), ours("host at end: load 2.31 on 16 CPUs, no other K2 job"));
        let s = host_sample(7, 4, 1, &HostExtra::default(), Duration::from_millis(20));
        assert_eq!((s.at, s.cpus, s.other_jobs, s.quiet), (7, 4, 1, Some(false)), "another K2 job: never quiet");
        assert_eq!(s.steal_permille.is_some(), cfg!(target_os = "linux"), "Linux reports steal, macOS null");
        assert_eq!(gib(25 * (1 << 30) + (3 << 30) / 10), "25.3G");
    }

    /// GPU jobs S2: the stamp says whether the host was quiet and why not
    /// (K2 jobs, a foreign lock, load ≥ 0.25 × CPUs, the GPU ≥ 5% busy).
    #[test]
    fn host_line_says_quiet_host() {
        let quiet = HostSample { at: 1, load1_milli: 1_000, cpus: 16, steal_permille: Some(0), other_jobs: 0, quiet: Some(true), ..Default::default() };
        assert_eq!(host_line("start", &quiet), ours("host at start: load 1.00 on 16 CPUs, steal 0.0%, no other K2 job, quiet host: yes"));
        let gpu = HostSample { gpu_busy_pct: Some(2), ..quiet.clone() };
        assert_eq!(host_line("start", &gpu), ours("host at start: load 1.00 on 16 CPUs, steal 0.0%, no other K2 job, GPU 2% busy, quiet host: yes"));
        let loud = HostSample { load1_milli: 4_000, other_jobs: 1, foreign_lock: true, gpu_busy_pct: Some(41), quiet: Some(false), ..quiet };
        assert_eq!(
            host_line("end", &loud),
            ours("host at end: load 4.00 on 16 CPUs, steal 0.0%, 1 other K2 job, GPU 41% busy, quiet host: no (1 other K2 job, a foreign lock is held, load 4.00 ≥ 4.00, GPU 41% busy)")
        );
        let j = serde_json::to_string(&HostSample { at: 1, load1_milli: 1, cpus: 1, steal_permille: None, other_jobs: 0, ..Default::default() }).unwrap();
        assert!(!j.contains("quiet") && !j.contains("gpu") && !j.contains("foreign"), "an older reader's JSON: {j}");
    }

    /// 0.46.13: the job's `K2_QUIET_HOST` / `K2_QUIET_HOST_WHY` and its
    /// "host at start" line come from one verdict: yes, no (with the same
    /// reason text), and none for a stamp without one.
    #[test]
    fn quiet_env_and_the_log_line_share_one_verdict() {
        let quiet = HostSample { at: 1, load1_milli: 1_000, cpus: 16, other_jobs: 0, quiet: Some(true), ..Default::default() };
        assert_eq!(quiet_verdict(&quiet), Some(Ok(())));
        assert_eq!(quiet_env(&quiet), vec![("K2_QUIET_HOST".to_string(), "yes".to_string())]);
        assert!(host_line("start", &quiet).ends_with(", quiet host: yes"));

        let loud = HostSample { load1_milli: 5_000, other_jobs: 2, gpu_busy_pct: Some(9), quiet: Some(false), ..quiet.clone() };
        let why = ours("2 other K2 jobs, load 5.00 ≥ 4.00, GPU 9% busy");
        assert_eq!(quiet_verdict(&loud), Some(Err(why.to_string())));
        assert_eq!(quiet_env(&loud), vec![("K2_QUIET_HOST".to_string(), "no".to_string()), ("K2_QUIET_HOST_WHY".to_string(), why.to_string())]);
        assert_eq!(host_line("start", &loud), ours(&format!("host at start: load 5.00 on 16 CPUs, 2 other K2 jobs, GPU 9% busy, quiet host: no ({why})")));

        // Every not-quiet reason: the env's why is the line's parenthesis.
        for h in [
            HostSample { other_jobs: 1, ..quiet.clone() },
            HostSample { foreign_lock: true, ..quiet.clone() },
            HostSample { load1_milli: 4_000, ..quiet.clone() },
            HostSample { gpu_busy_pct: Some(5), ..quiet.clone() },
        ] {
            let env = quiet_env(&h);
            assert_eq!(env[0], ("K2_QUIET_HOST".to_string(), "no".to_string()), "{h:?}");
            assert_eq!(env.len(), 2, "{env:?}");
            assert!(host_line("start", &h).ends_with(&format!(", quiet host: no ({})", env[1].1)), "{h:?}");
        }

        let older = HostSample { quiet: None, ..loud.clone() };
        assert_eq!((quiet_verdict(&older), quiet_env(&older)), (None, vec![]), "a stamp without a verdict sets nothing");

        // The real reading: the stamp the env and the line both use.
        let now = host_now(3, 16, 1, &HostExtra::default());
        assert_eq!((now.at, now.steal_permille, now.quiet), (3, None, Some(false)), "no steal window; another K2 job: never quiet");
        assert_eq!(quiet_env(&now)[1].1.split(", ").next(), Some(ours("1 other K2 job").as_str()));
    }

    /// GPU jobs S4: busy average and max, and memory peaks over the value
    /// at the start (the whole device), folded from sysfs readings.
    #[test]
    fn gpu_watch_folds_busy_and_memory_over_the_start() {
        let d = crate::util::temp_dir("gpu-use");
        let dev = d.join("bus/pci/devices/0000:c4:00.0");
        std::fs::create_dir_all(&dev).unwrap();
        let write = |busy: u64, vram: u64, gtt: u64| {
            std::fs::write(dev.join("gpu_busy_percent"), format!("{busy}\n")).unwrap();
            std::fs::write(dev.join("mem_info_vram_used"), format!("{vram}\n")).unwrap();
            std::fs::write(dev.join("mem_info_gtt_used"), format!("{gtt}\n")).unwrap();
        };
        write(3, 100 << 20, 1 << 30);
        let mut w = GpuWatch::new("0000:c4:00.0", read_gpu(&d, "0000:c4:00.0"));
        for (b, v, g) in [(40, 300 << 20, 3 << 30), (98, 612 << 20, 4 << 30), (10, 200 << 20, 2 << 30)] {
            write(b, v, g);
            w.fold(&read_gpu(&d, "0000:c4:00.0"));
        }
        let u = w.usage("AMD Radeon Test APU");
        assert_eq!((u.busy_avg_pct, u.busy_max_pct, u.samples), (Some(49), Some(98), 3));
        assert_eq!((u.vram_peak_bytes, u.gtt_peak_bytes), (Some(512 << 20), Some(3 << 30)), "peak minus the start");
        assert_eq!(u.source, "sysfs-device");
        assert_eq!(gpu_line(&u), "GPU AMD Radeon Test APU: busy avg 49% (max 98%), VRAM +0.5G, GTT +3.0G (the whole device over 3 sample(s), the host's own use included)");
        // Intel: no counters, still a line that says so.
        let mut i = GpuWatch::new("0000:00:02.0", read_gpu(&d, "0000:00:02.0"));
        i.fold(&read_gpu(&d, "0000:00:02.0"));
        let u = i.usage("");
        assert_eq!((u.model.as_str(), u.busy_avg_pct, u.vram_peak_bytes), ("0000:00:02.0", None, None));
        assert!(gpu_line(&u).contains("busy % not reported by this driver"), "{}", gpu_line(&u));
        // An older reader's JSON: no gpu key without a GPU.
        let r = ResWatch::new(Source::None).resources(Some(1));
        assert!(!serde_json::to_string(&r).unwrap().contains("gpu"));
    }

    /// S6: the watch keeps the peak, says nothing within the budget plus
    /// 10% and stops the job above it; the footer names the job's own peak.
    #[test]
    fn gpu_mem_watch_stops_only_over_the_budget() {
        use k2_node_proto::gpu::GpuMemUsage;
        let cap = 2u64 << 30;
        let mut w = GpuMemWatch::new(cap);
        let at = |b: u64| GpuMemUsage { bytes: b, ..Default::default() };
        assert_eq!(w.fold(&at(1 << 30)), None);
        assert_eq!(w.fold(&at(cap + cap / 10)), None, "within the 10%");
        assert_eq!(w.peak, Some(cap + cap / 10));
        let d = w.fold(&at(3 << 30)).expect("over the budget: stop");
        assert!(d.contains("3.0G") && d.contains("--gpu-mem is 2.0G"), "{d}");
        assert_eq!((w.peak, w.samples), (Some(3 << 30), 3));
        let mut g = GpuWatch::new("0000:c4:00.0", GpuReading::default()).usage("AMD Radeon Test APU");
        w.fill(&mut g);
        assert_eq!((g.job_mem_peak_bytes, g.mem_limit_bytes), (Some(3 << 30), Some(cap)));
        assert!(gpu_line(&g).ends_with("; this job's own GPU memory: peak 3.0G of --gpu-mem 2.0G"), "{}", gpu_line(&g));
        g.job_mem_peak_bytes = None;
        assert!(gpu_line(&g).ends_with("not read (--gpu-mem 2.0G)"), "{}", gpu_line(&g));
    }

    #[test]
    fn gpu_busy_reads_sysfs() {
        let d = crate::util::temp_dir("gpu-busy");
        let dev = d.join("bus/pci/devices/0000:c4:00.0");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::write(dev.join("gpu_busy_percent"), "37\n").unwrap();
        assert_eq!(gpu_busy_pct(&d, "0000:c4:00.0"), Some(37));
        assert_eq!(gpu_busy_pct(&d, "0000:c5:00.0"), None, "Intel: no file");
        assert_eq!(gpu_busy_pct(&d, "../../etc"), None);
    }

    /// GPU jobs S2: `--exclusive --gpu` waits for a quiet host, and at the
    /// limit starts anyway with the reason (never a hang).
    #[tokio::test]
    async fn wait_quiet_waits_then_gives_up_with_why() {
        let mut n = 0;
        let w = wait_quiet(
            || {
                n += 1;
                if n < 3 { (8_000, vec![60]) } else { (500, vec![1]) }
            },
            16,
            Duration::from_secs(5),
            Duration::from_millis(5),
        )
        .await;
        assert_eq!(w.not_quiet, None, "quiet on the third look");
        assert_eq!(n, 3);
        let w = wait_quiet(|| (8_000, vec![60]), 16, Duration::from_millis(40), Duration::from_millis(5)).await;
        assert_eq!(w.not_quiet.as_deref(), Some("load 8.00 ≥ 4.00, GPU 60% busy"));
        assert!(w.waited >= Duration::from_millis(40) && w.waited < Duration::from_secs(5), "{:?}", w.waited);
    }
}
