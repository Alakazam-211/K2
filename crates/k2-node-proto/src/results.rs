//! Results back (research-distributed-compute-gaps-v1 G1/G2, PRD §11.4):
//! the artifact globs a plan carries, what the node collected, and the
//! JUnit test summary parsed from those files.
//!
//! Both ends use this module: the controller checks globs at submit and
//! merges the summaries of a sharded run; the node matches globs, hashes
//! the files and parses JUnit after the command exits. Test names and
//! failure messages are program output (untrusted text): they go into
//! the job record and `--failures`, never into a wake message.

use serde::{Deserialize, Serialize};

/// Offer feature: this node collects `--artifact` globs, parses JUnit and
/// answers `artifact_get` (older nodes refuse a plan with `artifacts`:
/// its digest changes, so the controller never sends one there).
pub const FEATURE_ARTIFACTS: &str = "artifacts";

/// Offer feature (GH#80): this node takes `artifact_get`'s `offset` and
/// `window`, paces a pull by `artifact_ack` and stops on
/// `artifact_cancel`. An older node sends the whole file at once, from
/// the start, and can't be stopped; the controller never sends it those.
pub const FEATURE_ARTIFACT_FLOW: &str = "artifact-flow";

/// Offer feature (0.46.7, CE-4): every result carries
/// [`Outputs::tools_used`], the versions the job's own PATH resolved to
/// (and the receipt carries them too). An older node sends none; its
/// receipt's node-wide `tools` map is all there is (`basis: node-probe`).
pub const FEATURE_TOOLS_USED: &str = "tools-used";
/// Offer feature (0.46.7, CE-14 + CE-19): every result carries
/// [`Outputs::resources`] (peak memory, CPU time) and [`Outputs::host`]
/// (load, CPUs, steal and other jobs at start and end). Older node: both
/// absent.
pub const FEATURE_JOB_RESOURCES: &str = "job-resources";

/// Most entries in [`Outputs::tools_used`], and the longest value.
pub const MAX_TOOLS_USED: usize = 48;
pub const MAX_TOOL_VALUE: usize = 160;

pub const MAX_GLOBS: usize = 32;
pub const MAX_GLOB_LEN: usize = 512;
/// Files one job may keep as artifacts.
pub const MAX_FILES: usize = 1000;
/// One artifact file (the LAN cap, §11.4).
pub const MAX_FILE_BYTES: u64 = 500 << 20;
/// One artifact pulled over the relay.
pub const RELAY_MAX_FILE_BYTES: u64 = 100 << 20;
/// Everything one job keeps.
pub const MAX_TOTAL_BYTES: u64 = 2 << 30;
/// Directory entries one glob may visit (a huge target dir can't stall the node).
pub const MAX_VISITS: usize = 200_000;
/// How long the node keeps artifacts (§13 retention).
pub const KEEP_SECS: i64 = 7 * 86_400;
/// Failing tests kept per summary.
pub const MAX_FAILING: usize = 200;
/// One failure message, after trimming to its first lines.
pub const MAX_MESSAGE_CHARS: usize = 600;
pub const MAX_MESSAGE_LINES: usize = 6;
/// Largest JUnit file the node parses.
pub const MAX_JUNIT_BYTES: u64 = 64 << 20;
/// Notes kept per job (glob matched nothing, a cap was hit, …).
pub const MAX_NOTES: usize = 32;

/// One collected file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactInfo {
    /// The path as matched, `/`-separated, relative to the job's working
    /// directory (or `target/…` for the node's cargo target dir).
    pub name: String,
    pub sha256: String,
    pub bytes: u64,
}

/// One failing test case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailingTest {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// `failure` or `error`.
    pub kind: String,
    /// The first lines of the failure text (program output: untrusted).
    pub message: String,
    /// Which shard ran it (sharded runs only, 1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shard: Option<u32>,
}

/// Counts and failures from one or more JUnit files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSummary {
    pub total: u64,
    pub passed: u64,
    pub failed: u64,
    pub errors: u64,
    pub skipped: u64,
    pub failing: Vec<FailingTest>,
    /// More failures than [`MAX_FAILING`] (the counts stay exact).
    #[serde(default)]
    pub truncated: bool,
    /// The JUnit files these came from.
    #[serde(default)]
    pub sources: Vec<String>,
}

impl TestSummary {
    /// No failed or errored test.
    pub fn passed_all(&self) -> bool {
        self.failed == 0 && self.errors == 0
    }

    /// Add `other` to `self` (counts add up; failures append, capped).
    pub fn absorb(&mut self, other: &TestSummary) {
        self.total += other.total;
        self.passed += other.passed;
        self.failed += other.failed;
        self.errors += other.errors;
        self.skipped += other.skipped;
        self.truncated |= other.truncated;
        for f in &other.failing {
            if self.failing.len() >= MAX_FAILING {
                self.truncated = true;
                break;
            }
            self.failing.push(f.clone());
        }
        for s in &other.sources {
            if !self.sources.contains(s) {
                self.sources.push(s.clone());
            }
        }
    }
}

/// What a job produced besides its log (stored on the node ledger, sent
/// in the terminal `state`, kept on the controller's job row).
///
/// From 0.46.7 a node with [`FEATURE_TOOLS_USED`] / [`FEATURE_JOB_RESOURCES`]
/// sends `Outputs` for every end (not only with `--artifact`); the new
/// fields are absent when empty, so an older controller reads the same
/// object it always did (no `deny_unknown_fields`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outputs {
    pub artifacts: Vec<ArtifactInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<TestSummary>,
    /// Short node-written notes ("target/x/*.xml matched nothing").
    #[serde(default)]
    pub notes: Vec<String>,
    /// CE-4: what the job's PATH really resolved to, probed with the job's
    /// env and working directory after its toolchains were resolved and
    /// before the command started. Keys: `rustc`, `cargo`,
    /// `cargo-nextest` (the version, e.g. `1.99.0`), `rust-toolchain`
    /// (the active toolchain, e.g. `1.99.0-x86_64-unknown-linux-gnu`),
    /// `rust-components` (comma list of [`crate::needs::RUST_COMPONENTS`]
    /// installed in it), `rust-targets` (comma list of its compile targets,
    /// k2-node 0.46.13), and one key per mise need (`node` → `22.23.4`,
    /// the tool name as the need names it). A tool not on PATH is absent.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tools_used: std::collections::BTreeMap<String, String>,
    /// CE-14: peak memory and CPU time of the whole job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<JobResources>,
    /// CE-19: the node's load at the job's start and end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostStamps>,
    /// prd-compute-blacksmith-class-v1 §4.5.1 (`job-stats`): the job's CPU,
    /// memory, IO and load series. Absent from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<crate::gens::JobStats>,
    /// §4.1.9 (`cache-gens`): the generation the job forked and whether its
    /// fork committed. Absent without generations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<crate::gens::CacheResult>,
    /// §4.7.2 (`setup-snapshots`): each setup step's hit or run.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup: Vec<crate::gens::SetupResult>,
    /// prd-compute-mac-no-lan-v1 §5.6: every host a Mac no-lan job reached
    /// or tried through its egress proxy, allowed or refused, with bytes.
    /// Absent otherwise (and from an older node; an older controller
    /// ignores it).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_hosts: Vec<NetworkHost>,
    /// 0.47.5 (protocol 12 servers only): a `failed / disk_budget` end
    /// whose warm slot started big (left by earlier jobs) and whose own
    /// growth stayed under the budget, so a cold build would fit. The
    /// reason stays `disk_budget`; the server retries the job once with
    /// `Src.cold_slot`. Never set for a job that already ran with
    /// `cold_slot`. Absent when false, so an older server reads the
    /// plain `disk_budget` end it always did (and never retries it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disk_budget_inherited: bool,
}

/// One row of a no-lan job's host list (`Outputs.network_hosts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkHost {
    pub host: String,
    pub port: u16,
    /// `allowed`, `refused` (the no-lan rule) or `failed` (DNS, connect).
    pub verdict: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub addr: Option<String>,
    /// Tunnels (allowed) or tries (refused, failed).
    pub conns: u64,
    /// Bytes from the host to the job.
    pub bytes_in: u64,
    /// Bytes from the job to the host.
    pub bytes_out: u64,
}

/// Host list rows a result carries (the job log has its own cap).
pub const MAX_NETWORK_HOSTS: usize = 200;

/// 0.47.6: live working-set readings (taken while the job ran, never the
/// one at teardown) behind a reported `peak_working_bytes`. Fewer (a job
/// shorter than ~2 s, an adopted job that had already ended) can miss the
/// real peak: the node doesn't send one, and right-sizing keeps the raw
/// peak for a result that has fewer.
pub const MIN_WORKING_SAMPLES: u32 = 3;

/// CE-14: what one job used, all processes together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobResources {
    /// Peak memory in bytes (`None`: nothing could be read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_mem_bytes: Option<u64>,
    /// [`mem_source`] codes: how `peak_mem_bytes` was measured.
    pub mem_source: String,
    /// CPU time in milliseconds, user + system, every process of the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    /// [`cpu_source`] codes.
    pub cpu_source: String,
    /// The memory limit the job ran under (its `--mem` or the node's
    /// share), so `mem_cap` ends can say "used 25.3G of 24G".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_limit_bytes: Option<u64>,
    /// GPU jobs S4 (0.46.11): what the job's GPU did while it ran. Absent
    /// without `--gpu` (and from an older node).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuUse>,
    /// 0.47.6: the highest working set read from the job's cgroup
    /// (`memory.stat`: anon, shmem, unreclaimable slab, kernel stacks,
    /// page tables), without the page cache `peak_mem_bytes` counts. What
    /// right-sizing reads when it's there. Absent off a cgroup (macOS: its
    /// footprint has no page cache in it) and from an older node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_working_bytes: Option<u64>,
    /// 0.47.6: the live readings behind `peak_working_bytes` (sent with
    /// it). A node sends a working set only after enough of them; the
    /// controller checks the count again before sizing by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_samples: Option<u32>,
}

/// GPU jobs S4: a GPU job's GPU, sampled once a second from the device's
/// sysfs. **The whole device**: the host's own use (a desktop on an iGPU)
/// is in it too; per-job numbers come later (DRM fdinfo).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuUse {
    /// The model (`HostFacts.gpus[].model`), else its PCI ids.
    pub model: String,
    pub pci: String,
    /// The mean `gpu_busy_percent` over the samples (`None`: the driver
    /// doesn't report it, Intel).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_avg_pct: Option<u32>,
    /// The most `gpu_busy_percent` seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_max_pct: Option<u32>,
    /// The highest `mem_info_vram_used` over its value at the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_peak_bytes: Option<u64>,
    /// The highest `mem_info_gtt_used` over its value at the start (an
    /// APU's GPU memory comes from system RAM: this is that).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gtt_peak_bytes: Option<u64>,
    pub samples: u32,
    /// [`gpu_source`] codes.
    pub source: String,
    /// GPU jobs S6: the most GPU memory the job's **own** processes held
    /// (every resident region, each DRM client once), as root read it from
    /// their DRM fdinfo ([`gpu_source::DRM_FDINFO`]). Absent where it
    /// wasn't read (an older executor, or no budget to watch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_mem_peak_bytes: Option<u64>,
    /// GPU jobs S6: the GPU memory budget the job ran under (`--gpu-mem`,
    /// or the default on a unified device); a `gpu_mem_cap` end says "used
    /// 2.6G of 2.0G".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_limit_bytes: Option<u64>,
}

/// How [`GpuUse`] was measured.
pub mod gpu_source {
    /// The device's sysfs counters (`gpu_busy_percent`,
    /// `mem_info_vram_used`, `mem_info_gtt_used`): the whole device.
    pub const SYSFS_DEVICE: &str = "sysfs-device";
    /// S6: `GpuUse.job_mem_peak_bytes`: the DRM fdinfo of the job unit's
    /// own processes (`drm-resident-*`, else `drm-memory-*`), read by root.
    pub const DRM_FDINFO: &str = "drm-fdinfo";
}

/// How [`JobResources::peak_mem_bytes`] was measured.
pub mod mem_source {
    /// cgroup v2 `memory.peak` (Linux ≥ 5.19): exact.
    pub const MEMORY_PEAK: &str = "memory.peak";
    /// The highest `memory.current` the node sampled (older kernels).
    pub const CGROUP_SAMPLED: &str = "cgroup-sampled";
    /// The highest summed memory of the job's process tree the node sampled
    /// (macOS: each process's phys_footprint since 0.46.20; Linux without a
    /// cgroup: RSS): a floor, not exact.
    pub const RSS_SAMPLED: &str = "rss-sampled";
    pub const NONE: &str = "none";
}

/// How [`JobResources::cpu_ms`] was measured.
pub mod cpu_source {
    /// cgroup v2 `cpu.stat` `usage_usec`: exact.
    pub const CPU_STAT: &str = "cpu.stat";
    /// The last CPU time of the job's process group the node sampled
    /// (`ps`, once a second): misses at most the final second.
    pub const PS_SAMPLED: &str = "ps-sampled";
    pub const NONE: &str = "none";
}

/// CE-19: the node at one moment of a job's life.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSample {
    /// Node clock, unix seconds.
    pub at: i64,
    /// The 1-minute load average × 1000.
    pub load1_milli: u64,
    /// CPUs the node has.
    pub cpus: u32,
    /// CPU steal over about one second, in tenths of a percent (Linux
    /// `/proc/stat`; `None` on macOS or when unreadable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steal_permille: Option<u32>,
    /// Other K2 jobs running on the node then (every server's; count only).
    pub other_jobs: u32,
    /// GPU jobs S2 (0.46.11): another tool held one of the node's foreign
    /// locks (a CI runner's job lock). Absent = no.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub foreign_lock: bool,
    /// GPU jobs S2: the job's GPU's `gpu_busy_percent` then (the whole
    /// device: the host's own use counts). Absent without a GPU, or where
    /// the driver doesn't report it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_busy_pct: Option<u32>,
    /// GPU jobs S2: was the host quiet ([`quiet_why`])? Absent from an older
    /// node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<bool>,
}

/// A quiet host's 1-minute load: under this fraction of its CPUs
/// (thousandths: 250 = 0.25 × CPUs).
pub const QUIET_LOAD_PER_CPU_MILLI: u64 = 250;
/// A quiet GPU: under this `gpu_busy_percent`.
pub const QUIET_GPU_BUSY_PCT: u32 = 5;

/// Why a host isn't quiet (GPU jobs S2), or `None` when it is: no other
/// K2 job, no foreign lock held, the 1-minute load under 0.25 × its CPUs,
/// and its GPU (when known) under 5% busy. Load outside K2 counts too,
/// which is the point: a benchmark wants to know. `brand` names the
/// jobs in the reader's brand (`K2`, `K5`): this crate has no brand of its
/// own, and the node's log line and the controller's `quietWhy` must say
/// the same words.
pub fn quiet_why(brand: &str, load1_milli: u64, cpus: u32, other_jobs: u32, foreign_lock: bool, gpu_busy_pct: Option<u32>) -> Option<String> {
    let mut why = Vec::new();
    if other_jobs > 0 {
        why.push(if other_jobs == 1 { format!("1 other {brand} job") } else { format!("{other_jobs} other {brand} jobs") });
    }
    if foreign_lock {
        why.push("a foreign lock is held".into());
    }
    let limit = u64::from(cpus.max(1)) * QUIET_LOAD_PER_CPU_MILLI;
    if load1_milli >= limit {
        why.push(format!("load {}.{:02} ≥ {}.{:02}", load1_milli / 1000, (load1_milli % 1000) / 10, limit / 1000, (limit % 1000) / 10));
    }
    if let Some(b) = gpu_busy_pct.filter(|b| *b >= QUIET_GPU_BUSY_PCT) {
        why.push(format!("GPU {b}% busy"));
    }
    (!why.is_empty()).then(|| why.join(", "))
}

/// CE-19: [`HostSample`]s at the job's start and end.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStamps {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<HostSample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<HostSample>,
}

impl Outputs {
    /// Drop anything over the caps (a node can't flood the controller row).
    pub fn capped(mut self) -> Self {
        self.artifacts.truncate(MAX_FILES);
        self.notes.truncate(MAX_NOTES);
        while self.tools_used.len() > MAX_TOOLS_USED {
            self.tools_used.pop_last();
        }
        for v in self.tools_used.values_mut() {
            *v = clip(v, MAX_TOOL_VALUE);
        }
        for n in &mut self.notes {
            *n = clip(n, 300);
        }
        self.stats = self.stats.take().map(crate::gens::JobStats::downsampled);
        if let Some(c) = &mut self.cache {
            c.why = clip(&c.why, 300);
        }
        self.setup.truncate(crate::gens::MAX_SETUP_STEPS);
        self.network_hosts.truncate(MAX_NETWORK_HOSTS);
        for h in &mut self.network_hosts {
            h.host = clip(&h.host, 255);
            h.reason = h.reason.as_deref().map(|r| clip(r, 300));
            h.addr = h.addr.as_deref().map(|a| clip(a, 64));
        }
        if let Some(t) = &mut self.tests {
            if t.failing.len() > MAX_FAILING {
                t.failing.truncate(MAX_FAILING);
                t.truncated = true;
            }
            for f in &mut t.failing {
                f.name = clip(&f.name, 500);
                f.classname = f.classname.as_deref().map(|c| clip(c, 300));
                f.file = f.file.as_deref().map(|c| clip(c, 300));
                f.message = clip(&f.message, MAX_MESSAGE_CHARS);
            }
            t.sources.truncate(64);
        }
        self
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

// ── globs ────────────────────────────────────────────────────────────

/// Why a glob is refused, or `None` when it's fine. Globs are relative,
/// `/`-separated, never `..`, never absolute.
pub fn glob_refusal(g: &str) -> Option<&'static str> {
    if g.is_empty() || g.len() > MAX_GLOB_LEN || g.contains('\0') || g.contains('\\') {
        return Some("artifact_glob_invalid");
    }
    if g.starts_with('/') || g.starts_with('~') {
        return Some("artifact_glob_absolute");
    }
    if g.split('/').any(|s| s == "..") {
        return Some("artifact_glob_escapes");
    }
    if g.split('/').any(|s| s.is_empty()) {
        return Some("artifact_glob_invalid");
    }
    None
}

/// Check a whole list (count + each glob); the first problem.
pub fn check_globs(globs: &[String]) -> Result<(), (String, String)> {
    if globs.len() > MAX_GLOBS {
        return Err(("artifact_glob_invalid".into(), format!("at most {MAX_GLOBS} --artifact globs")));
    }
    for g in globs {
        if let Some(code) = glob_refusal(g) {
            return Err((code.into(), g.clone()));
        }
    }
    Ok(())
}

/// The glob's segments.
pub fn segments(g: &str) -> Vec<&str> {
    g.split('/').filter(|s| !s.is_empty() && *s != ".").collect()
}

/// Does one path segment match one glob segment (`*`, `?`, `[abc]` not
/// supported: literal)? `*` never matches a `/` (segments have none).
pub fn segment_match(pat: &str, name: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let n: Vec<char> = name.chars().collect();
    // Hidden files only match a pattern that starts with '.'.
    if n.first() == Some(&'.') && p.first() != Some(&'.') {
        return false;
    }
    let (mut pi, mut ni) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Does a whole `/`-separated relative path match the glob (with `**`)?
pub fn path_match(glob: &str, path: &str) -> bool {
    fn go(p: &[&str], n: &[&str]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some(&"**") => (0..=n.len()).any(|i| go(&p[1..], &n[i..])),
            Some(seg) => !n.is_empty() && segment_match(seg, n[0]) && go(&p[1..], &n[1..]),
        }
    }
    let p = segments(glob);
    let n: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    go(&p, &n)
}

/// True when a segment has no wildcard.
pub fn is_literal(seg: &str) -> bool {
    !seg.contains('*') && !seg.contains('?')
}

// ── JUnit ────────────────────────────────────────────────────────────

/// Does this look like a JUnit report (cheap sniff of the first bytes)?
pub fn looks_like_junit(head: &[u8]) -> bool {
    let s = String::from_utf8_lossy(&head[..head.len().min(4096)]);
    s.contains("<testsuite")
}

/// Parse one JUnit XML report (nextest, vitest, pytest, go-junit-report,
/// Maven surefire). Counts come from the `<testcase>` elements, never the
/// suite attributes. A case that passed after a retry (`flakyFailure`,
/// `rerunFailure` only) counts as passed.
pub fn parse_junit(xml: &str, source: &str) -> Result<TestSummary, String> {
    Ok(run_junit(xml, source, false)?.out)
}

/// Most cases [`parse_junit_cases`] returns from one report.
pub const MAX_CASES: usize = 200_000;
/// JUnit the controller parses into test history per job
/// (prd-compute-blacksmith-class-v1 §4.3.2): past it, history records
/// counts only and says so.
pub const MAX_HISTORY_JUNIT_BYTES: u64 = 20 << 20;

/// One test case's outcome (§4.3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseResult {
    Passed,
    Failed,
    Error,
    Skipped,
    /// Passed after a retry inside the run (nextest's `flakyFailure` /
    /// `flakyError`): flaky by the runner's own report.
    Flaky,
}

impl CaseResult {
    pub fn as_str(self) -> &'static str {
        match self {
            CaseResult::Passed => "passed",
            CaseResult::Failed => "failed",
            CaseResult::Error => "error",
            CaseResult::Skipped => "skipped",
            CaseResult::Flaky => "flaky",
        }
    }

    /// Failed or errored (what turns a check red).
    pub fn is_failure(self) -> bool {
        matches!(self, CaseResult::Failed | CaseResult::Error)
    }
}

/// One `<testcase>`: what [`parse_junit`] counts, kept whole. Names and
/// messages are program output (untrusted text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestCase {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub classname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub result: CaseResult,
    /// The `time` attribute in milliseconds (absent: none or unreadable).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_ms: Option<u64>,
    /// Retries inside the run: nextest's `flakyFailure`/`flakyError` on a
    /// pass, `rerunFailure`/`rerunError` on a failure.
    #[serde(default)]
    pub retries: u32,
    /// The first lines of the failure text (failed, error and flaky only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl TestCase {
    /// The id `k2 ci tests` shows: `classname::name`, or the name alone.
    pub fn test_id(&self) -> String {
        match &self.classname {
            Some(c) => format!("{c}::{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// Every case of one JUnit report (§4.3.2, BK-8): name, classname, result,
/// time, and nextest's retry elements, which [`parse_junit`] counts as a
/// pass and drops. Same reader as [`parse_junit`], so the counts agree:
/// a [`CaseResult::Flaky`] case is one of its `passed`. At most
/// [`MAX_CASES`].
pub fn parse_junit_cases(xml: &str, source: &str) -> Result<Vec<TestCase>, String> {
    let st = run_junit(xml, source, true)?;
    Ok(st.cases.unwrap_or_default())
}

/// `time="1.5"` (seconds) → 1500 ms. No floats: whole and fraction parts
/// are read as digits; anything else is `None`.
pub fn junit_time_ms(s: &str) -> Option<u64> {
    let s = s.trim();
    let (whole, frac) = s.split_once('.').unwrap_or((s, ""));
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !frac.bytes().all(|b| b.is_ascii_digit()) || whole.len() > 12 {
        return None;
    }
    let w: u64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let mut ms = 0u64;
    for (i, b) in frac.bytes().take(3).enumerate() {
        ms += u64::from(b - b'0') * [100, 10, 1][i];
    }
    w.checked_mul(1000)?.checked_add(ms)
}

fn run_junit(xml: &str, source: &str, keep_cases: bool) -> Result<JunitState, String> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_str(xml);
    r.config_mut().trim_text(false);
    let mut st = JunitState {
        out: TestSummary { sources: vec![source.to_string()], ..Default::default() },
        cases: keep_cases.then(Vec::new),
        ..Default::default()
    };
    loop {
        let ev = r.read_event().map_err(|e| format!("{source}: XML error at byte {}: {e}", r.buffer_position()))?;
        match ev {
            Event::Eof => break,
            Event::Start(e) => st.open(&e, false),
            // An empty `<testcase/>` never gets an `End`: the next
            // `<testcase>` or the end of the document closes it.
            Event::Empty(e) => st.open(&e, true),
            Event::End(e) => st.close(e.name().as_ref()),
            Event::Text(t) => st.text(&t.decode().map(|s| s.into_owned()).unwrap_or_default()),
            Event::CData(t) => st.text(&String::from_utf8_lossy(t.as_ref())),
            Event::GeneralRef(g) => {
                if let Ok(Some(ch)) = g.resolve_char_ref() {
                    st.text(&ch.to_string());
                } else {
                    let n = g.decode().map(|s| s.into_owned()).unwrap_or_default();
                    st.text(match n.as_str() {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            _ => {}
        }
    }
    if let Some(c) = st.case.take() {
        st.finish(c);
    }
    if !st.saw_root {
        return Err(format!("{source}: no <testsuite> or <testsuites> element"));
    }
    Ok(st)
}

/// The open test case while parsing.
#[derive(Default)]
struct Case {
    name: String,
    classname: Option<String>,
    file: Option<String>,
    /// `(kind, message attribute)` of the first failure/error.
    verdict: Option<(String, String)>,
    skipped: bool,
    text: String,
    in_verdict: bool,
    time_ms: Option<u64>,
    /// `flakyFailure` / `flakyError` elements (retried, then passed).
    flaky: u32,
    /// `rerunFailure` / `rerunError` elements (retried, still failed).
    reruns: u32,
    /// The first flaky element's message, and its text.
    flaky_msg: Option<String>,
    flaky_text: String,
    in_flaky: bool,
}

#[derive(Default)]
struct JunitState {
    out: TestSummary,
    case: Option<Case>,
    suite_file: Vec<Option<String>>,
    saw_root: bool,
    /// [`parse_junit_cases`] only.
    cases: Option<Vec<TestCase>>,
}

fn attr(e: &quick_xml::events::BytesStart<'_>, k: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref() == k)
        .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

impl JunitState {
    fn open(&mut self, e: &quick_xml::events::BytesStart<'_>, empty: bool) {
        let name = e.name().as_ref().to_vec();
        match name.as_slice() {
            b"testsuites" => self.saw_root = true,
            b"testsuite" => {
                self.saw_root = true;
                if !empty {
                    self.suite_file.push(attr(e, b"file"));
                }
            }
            b"testcase" => {
                if let Some(c) = self.case.take() {
                    self.finish(c);
                }
                self.case = Some(Case {
                    name: attr(e, b"name").unwrap_or_default(),
                    classname: attr(e, b"classname").filter(|s| !s.is_empty()),
                    file: attr(e, b"file").or_else(|| self.suite_file.last().cloned().flatten()),
                    time_ms: attr(e, b"time").as_deref().and_then(junit_time_ms),
                    ..Default::default()
                });
                if empty {
                    let c = self.case.take().unwrap_or_default();
                    self.finish(c);
                }
            }
            b"failure" | b"error" => {
                if let Some(c) = self.case.as_mut() {
                    // The first verdict wins; a later one adds no count.
                    if c.verdict.is_none() {
                        let kind = if name.as_slice() == b"error" { "error" } else { "failure" };
                        c.verdict = Some((kind.to_string(), attr(e, b"message").unwrap_or_default()));
                        c.in_verdict = !empty;
                    }
                }
            }
            b"skipped" => {
                if let Some(c) = self.case.as_mut() {
                    c.skipped = true;
                }
            }
            // nextest (and surefire) retries: counted by `parse_junit` as
            // the case's final result, kept by `parse_junit_cases`.
            b"flakyFailure" | b"flakyError" => {
                if let Some(c) = self.case.as_mut() {
                    c.flaky += 1;
                    if c.flaky_msg.is_none() {
                        c.flaky_msg = Some(attr(e, b"message").unwrap_or_default());
                        c.in_flaky = !empty;
                    }
                }
            }
            b"rerunFailure" | b"rerunError" => {
                if let Some(c) = self.case.as_mut() {
                    c.reruns += 1;
                }
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &[u8]) {
        match name {
            b"testcase" => {
                if let Some(c) = self.case.take() {
                    self.finish(c);
                }
            }
            b"testsuite" => {
                self.suite_file.pop();
            }
            b"failure" | b"error" => {
                if let Some(c) = self.case.as_mut() {
                    c.in_verdict = false;
                }
            }
            b"flakyFailure" | b"flakyError" => {
                if let Some(c) = self.case.as_mut() {
                    c.in_flaky = false;
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, s: &str) {
        if let Some(c) = self.case.as_mut() {
            if c.in_verdict && c.text.len() < 8192 {
                c.text.push_str(s);
            } else if c.in_flaky && c.flaky_text.len() < 8192 {
                c.flaky_text.push_str(s);
            }
        }
    }

    fn finish(&mut self, c: Case) {
        if let Some(cases) = self.cases.as_mut() {
            if cases.len() < MAX_CASES {
                let result = match &c.verdict {
                    Some((kind, _)) if kind == "error" => CaseResult::Error,
                    Some(_) => CaseResult::Failed,
                    None if c.skipped => CaseResult::Skipped,
                    None if c.flaky > 0 => CaseResult::Flaky,
                    None => CaseResult::Passed,
                };
                let message = match (&c.verdict, &c.flaky_msg) {
                    (Some((_, msg)), _) => Some(first_lines(if msg.trim().is_empty() { &c.text } else { msg })),
                    (None, Some(msg)) if result == CaseResult::Flaky => Some(first_lines(if msg.trim().is_empty() { &c.flaky_text } else { msg })),
                    _ => None,
                };
                let retries = if c.verdict.is_some() { c.reruns } else { c.flaky };
                cases.push(TestCase {
                    name: c.name.clone(),
                    classname: c.classname.clone(),
                    file: c.file.clone(),
                    result,
                    time_ms: c.time_ms,
                    retries,
                    message,
                });
            }
        }
        let out = &mut self.out;
        out.total += 1;
        match c.verdict {
            Some((kind, msg)) => {
                if kind == "error" {
                    out.errors += 1;
                } else {
                    out.failed += 1;
                }
                if out.failing.len() < MAX_FAILING {
                    out.failing.push(FailingTest {
                        name: c.name,
                        classname: c.classname,
                        file: c.file,
                        kind,
                        message: first_lines(if msg.trim().is_empty() { &c.text } else { &msg }),
                        shard: None,
                    });
                } else {
                    out.truncated = true;
                }
            }
            None if c.skipped => out.skipped += 1,
            None => out.passed += 1,
        }
    }
}

/// The first lines of a failure text, trimmed and capped.
pub fn first_lines(s: &str) -> String {
    let lines: Vec<&str> = s.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).take(MAX_MESSAGE_LINES).collect();
    clip(&lines.join("\n"), MAX_MESSAGE_CHARS)
}

/// Merge shard summaries (in shard order), tagging each failure with its
/// 1-based shard.
pub fn merge_shards(parts: &[(u32, &TestSummary)]) -> TestSummary {
    let mut out = TestSummary::default();
    for (shard, t) in parts {
        let mut tagged = (*t).clone();
        for f in &mut tagged.failing {
            f.shard = Some(*shard);
        }
        out.absorb(&tagged);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEXTEST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="nextest-run" tests="5" failures="2" errors="0">
  <testsuite name="k2-core" tests="5" disabled="0" errors="0" failures="2">
    <testcase name="compute::a::passes" classname="k2-core" timestamp="x" time="0.01"></testcase>
    <testcase name="compute::a::fails" classname="k2-core" time="0.02">
      <failure type="test failure">thread 'compute::a::fails' panicked at src/a.rs:10:5:
assertion `left == right` failed
  left: 1
 right: 2
note: run with `RUST_BACKTRACE=1`
more
more2</failure>
      <system-out>out</system-out>
    </testcase>
    <testcase name="compute::a::flaky" classname="k2-core">
      <flakyFailure type="test failure">first try</flakyFailure>
    </testcase>
    <testcase name="compute::a::errs" classname="k2-core"><error message="setup &amp; teardown &lt;bad&gt;"/></testcase>
    <testcase name="compute::a::ignored" classname="k2-core"><skipped/></testcase>
  </testsuite>
</testsuites>"#;

    #[test]
    fn nextest_junit_counts_and_failures() {
        let t = parse_junit(NEXTEST, "target/nextest/ci/junit.xml").unwrap();
        assert_eq!((t.total, t.passed, t.failed, t.errors, t.skipped), (5, 2, 1, 1, 1), "{t:?}");
        assert!(!t.passed_all());
        assert_eq!(t.failing.len(), 2);
        let f = &t.failing[0];
        assert_eq!(f.name, "compute::a::fails");
        assert_eq!(f.classname.as_deref(), Some("k2-core"));
        assert_eq!(f.kind, "failure");
        assert!(f.message.starts_with("thread 'compute::a::fails' panicked at src/a.rs:10:5:"), "{}", f.message);
        assert_eq!(f.message.lines().count(), MAX_MESSAGE_LINES, "first lines only: {}", f.message);
        assert_eq!(t.failing[1].kind, "error");
        assert_eq!(t.failing[1].message, "setup & teardown <bad>");
        assert_eq!(t.sources, vec!["target/nextest/ci/junit.xml".to_string()]);
    }

    /// prd-compute-blacksmith-class-v1 §4.3.2 (BK-8), §10 T1: every case,
    /// its time, and nextest's flaky element kept (a red test against
    /// today's parser, which counts it passed and drops it).
    #[test]
    fn junit_cases_keep_every_case_and_the_flaky_retry() {
        let cases = parse_junit_cases(NEXTEST, "target/nextest/ci/junit.xml").unwrap();
        let t = parse_junit(NEXTEST, "target/nextest/ci/junit.xml").unwrap();
        assert_eq!(cases.len() as u64, t.total, "the same cases parse_junit counts");
        let by = |n: &str| cases.iter().find(|c| c.name == n).unwrap();
        assert_eq!(by("compute::a::passes").result, CaseResult::Passed);
        assert_eq!(by("compute::a::passes").time_ms, Some(10));
        assert_eq!(by("compute::a::passes").message, None);
        let f = by("compute::a::fails");
        assert_eq!((f.result, f.time_ms), (CaseResult::Failed, Some(20)));
        assert!(f.message.as_deref().unwrap().starts_with("thread 'compute::a::fails' panicked"));
        let fl = by("compute::a::flaky");
        assert_eq!((fl.result, fl.retries), (CaseResult::Flaky, 1));
        assert_eq!(fl.message.as_deref(), Some("first try"));
        assert_eq!(fl.test_id(), "k2-core::compute::a::flaky");
        assert_eq!(by("compute::a::errs").result, CaseResult::Error);
        assert_eq!(by("compute::a::ignored").result, CaseResult::Skipped);
        // Flaky counts as one of parse_junit's passes, so the two agree.
        let passed = cases.iter().filter(|c| matches!(c.result, CaseResult::Passed | CaseResult::Flaky)).count() as u64;
        assert_eq!(passed, t.passed);
        // A failing case nextest retried keeps its reruns.
        let rerun = r#"<testsuite name="s"><testcase name="r" time="2.5"><failure message="third"/><rerunFailure message="first"/><rerunFailure message="second"/></testcase></testsuite>"#;
        let c = &parse_junit_cases(rerun, "j.xml").unwrap()[0];
        assert_eq!((c.result, c.retries, c.time_ms), (CaseResult::Failed, 2, Some(2500)));
        assert_eq!(c.message.as_deref(), Some("third"));
        assert_eq!(c.test_id(), "r");
        // The parse_junit counts and messages are unchanged by the new path.
        let t2 = parse_junit(rerun, "j.xml").unwrap();
        assert_eq!((t2.failed, t2.failing[0].message.as_str()), (1, "third"));
    }

    #[test]
    fn junit_time_is_read_without_floats() {
        assert_eq!(junit_time_ms("0.01"), Some(10));
        assert_eq!(junit_time_ms("1.5"), Some(1500));
        assert_eq!(junit_time_ms("12"), Some(12_000));
        assert_eq!(junit_time_ms("0.0004"), Some(0));
        assert_eq!(junit_time_ms(".25"), Some(250));
        assert_eq!(junit_time_ms(" 3.141 "), Some(3141));
        for bad in ["", ".", "-1", "1e3", "abc", "1.2.3", "NaN"] {
            assert_eq!(junit_time_ms(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn empty_testcases_and_bare_testsuite_and_file_attr() {
        let x = r#"<testsuite name="vitest" file="src/a.test.ts"><testcase name="a"/><testcase name="b"><failure message="boom"/></testcase><testcase name="c"/></testsuite>"#;
        let t = parse_junit(x, "junit.xml").unwrap();
        assert_eq!((t.total, t.passed, t.failed), (3, 2, 1));
        assert_eq!(t.failing[0].message, "boom");
        assert_eq!(t.failing[0].file.as_deref(), Some("src/a.test.ts"));
    }

    #[test]
    fn not_junit_and_broken_xml_are_errors() {
        assert!(parse_junit("<root/>", "x.xml").is_err());
        assert!(parse_junit("<testsuite><testcase name='a'></testsuite>", "x.xml").is_err());
        assert!(looks_like_junit(NEXTEST.as_bytes()));
        assert!(!looks_like_junit(b"<project/>"));
    }

    #[test]
    fn failing_list_caps_but_counts_stay_exact() {
        let mut x = String::from("<testsuite>");
        for i in 0..(MAX_FAILING + 5) {
            x.push_str(&format!("<testcase name=\"t{i}\"><failure message=\"m\"/></testcase>"));
        }
        x.push_str("</testsuite>");
        let t = parse_junit(&x, "j.xml").unwrap();
        assert_eq!(t.failed as usize, MAX_FAILING + 5);
        assert_eq!(t.failing.len(), MAX_FAILING);
        assert!(t.truncated);
    }

    #[test]
    fn merge_tags_shards_and_adds_counts() {
        let a = parse_junit(NEXTEST, "a").unwrap();
        let b = parse_junit(r#"<testsuite><testcase name="x"/></testsuite>"#, "b").unwrap();
        let m = merge_shards(&[(1, &a), (2, &b)]);
        assert_eq!((m.total, m.passed, m.failed, m.errors), (6, 3, 1, 1));
        assert!(m.failing.iter().all(|f| f.shard == Some(1)));
        assert_eq!(m.sources, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn globs_are_relative_and_match_with_double_star() {
        assert_eq!(glob_refusal("/etc/passwd"), Some("artifact_glob_absolute"));
        assert_eq!(glob_refusal("a/../../b"), Some("artifact_glob_escapes"));
        assert_eq!(glob_refusal("a//b"), Some("artifact_glob_invalid"));
        assert_eq!(glob_refusal(""), Some("artifact_glob_invalid"));
        assert_eq!(glob_refusal("target/nextest/**/junit.xml"), None);
        assert!(path_match("target/nextest/**/junit.xml", "target/nextest/ci/junit.xml"));
        assert!(path_match("target/nextest/**/junit.xml", "target/nextest/junit.xml"));
        assert!(!path_match("target/nextest/**/junit.xml", "target/other/junit.xml"));
        assert!(path_match("dist/*.tar.gz", "dist/k2-1.tar.gz"));
        assert!(!path_match("dist/*.tar.gz", "dist/sub/k2.tar.gz"));
        assert!(path_match("**/*.xml", "a/b/c.xml"));
        assert!(path_match("report-?.txt", "report-1.txt"));
        assert!(!path_match("*", ".hidden"), "hidden files need an explicit dot");
        assert!(path_match(".k2/*", ".k2/x"));
        assert!(check_globs(&vec!["a".to_string(); MAX_GLOBS + 1]).is_err());
    }

    #[test]
    fn outputs_cap_trims_hostile_sizes() {
        let o = Outputs {
            artifacts: vec![ArtifactInfo { name: "a".into(), sha256: "s".into(), bytes: 1 }; MAX_FILES + 3],
            tests: Some(TestSummary {
                failing: vec![FailingTest { name: "n".repeat(2000), classname: None, file: None, kind: "failure".into(), message: "m".repeat(5000), shard: None }; MAX_FAILING + 1],
                ..Default::default()
            }),
            notes: vec!["n".into(); MAX_NOTES + 4],
            tools_used: (0..MAX_TOOLS_USED + 5).map(|i| (format!("t{i:02}"), "v".repeat(MAX_TOOL_VALUE + 9))).collect(),
            ..Default::default()
        }
        .capped();
        assert_eq!(o.tools_used.len(), MAX_TOOLS_USED);
        assert!(o.tools_used.values().all(|v| v.chars().count() == MAX_TOOL_VALUE));
        assert_eq!(o.artifacts.len(), MAX_FILES);
        assert_eq!(o.notes.len(), MAX_NOTES);
        let t = o.tests.unwrap();
        assert_eq!(t.failing.len(), MAX_FAILING);
        assert!(t.truncated);
        assert!(t.failing[0].message.chars().count() <= MAX_MESSAGE_CHARS);
    }

    /// 0.47.5: `disk_budget_inherited` is absent when false (every other
    /// end reads byte for byte as before), an end without it reads false,
    /// and a reader that doesn't know it (a 0.47.4 server: no
    /// `deny_unknown_fields` on `Outputs` or `StateUpdate`) reads the rest
    /// of the end as it always did.
    #[test]
    fn the_inherited_flag_is_absent_when_false_and_old_readers_skip_it() {
        assert_eq!(serde_json::to_string(&Outputs::default()).unwrap(), r#"{"artifacts":[],"notes":[]}"#);
        let o = Outputs { notes: vec!["n".into()], disk_budget_inherited: true, ..Default::default() };
        let text = serde_json::to_string(&o.clone().capped()).unwrap();
        assert_eq!(text, r#"{"artifacts":[],"notes":["n"],"disk_budget_inherited":true}"#, "kept through capped()");
        assert_eq!(serde_json::from_str::<Outputs>(&text).unwrap(), o);
        let old: Outputs = serde_json::from_str(r#"{"artifacts":[],"notes":["n"]}"#).unwrap();
        assert!(!old.disk_budget_inherited, "an older node's end: false");
        // What a 0.47.4 server reads: the same struct without the field.
        #[derive(Debug, Deserialize)]
        struct Outputs0474 {
            artifacts: Vec<ArtifactInfo>,
            #[serde(default)]
            notes: Vec<String>,
        }
        let seen: Outputs0474 = serde_json::from_str(&text).unwrap();
        assert!(seen.artifacts.is_empty() && seen.notes == ["n"], "{seen:?}");
        // The frame it rides in reads it too, and so would an older reader.
        let frame = serde_json::json!({
            "job_id": "j", "generation": 1, "state": "failed", "reason": "disk_budget", "detail": "d", "at": 5,
            "exit": null, "src": null, "log_seq": 3, "outputs": serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        });
        let s: crate::frames::StateUpdate = serde_json::from_value(frame).unwrap();
        assert_eq!(s.reason.as_deref(), Some(crate::share::codes::DISK_BUDGET), "the reason stays disk_budget");
        assert!(s.outputs.is_some_and(|o| o.disk_budget_inherited));
        let newer: Outputs = serde_json::from_str(r#"{"artifacts":[],"notes":[],"from_a_newer_node":1}"#).unwrap();
        assert_eq!(newer, Outputs::default(), "never deny_unknown_fields");
    }
}
