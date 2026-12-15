//! A job's memory, as the node's limits see it (0.47.6, compute care
//! item 2).
//!
//! - [`MemCapWatch`]: the soft memory cap of a job with no kernel limit
//!   (macOS, or Linux without a cgroup leaf). One reading over the cap
//!   doesn't end the job: a build's short spike over its `--mem` (10-20%
//!   is what ended good jobs before) is not an overrun. It ends after
//!   [`MEM_CAP_CONSECUTIVE`] readings in a row over the cap that span at
//!   least [`MEM_CAP_MIN_OVER_MS`] (about 2 s at the node's 1 s reading);
//!   a reading at or under the cap starts over. A clear runaway, one
//!   reading at or above [`MEM_CAP_RUNAWAY_PCT`]% of the cap, ends it
//!   at once (a Mac has no kernel limit to stop it).
//! - [`parse_memory_stat`]: a cgroup's working set from `memory.stat`,
//!   without the page cache the kernel can drop. `memory.peak` counts that
//!   cache too, so on a warm Linux node a job that read a lot of files
//!   looks far bigger than what it needs.
//! - [`memory_high`]: the throttle point under a job's hard limit, 90% of
//!   it in bytes. systemd reads `MemoryHigh=90%` against the host's RAM,
//!   not the unit's `MemoryMax`, so it is always written as a number.

/// Readings in a row over the cap that end a job.
pub const MEM_CAP_CONSECUTIVE: u32 = 3;
/// And the time from the first of them to the last, so a short reading
/// cadence (a short `--stall-timeout` reads faster than once a second)
/// doesn't make the watch quicker to end a job.
pub const MEM_CAP_MIN_OVER_MS: u64 = 1_500;
/// One reading at or above this share of the cap ends the job at once.
pub const MEM_CAP_RUNAWAY_PCT: u64 = 150;

/// Folds a job's memory readings against its soft cap.
#[derive(Debug, Clone)]
pub struct MemCapWatch {
    pub cap: u64,
    /// Readings in a row over the cap.
    over: u32,
    /// When the first of them was read (ms since the job started).
    first_over_ms: Option<u64>,
}

impl MemCapWatch {
    pub fn new(cap: u64) -> Self {
        Self { cap, over: 0, first_over_ms: None }
    }

    /// One reading, `mem` bytes, `at_ms` after the job started. `true`:
    /// the job stayed over its cap, or ran away past it; end it
    /// (`mem_cap`).
    pub fn fold(&mut self, at_ms: u64, mem: u64) -> bool {
        if u128::from(mem) * 100 >= u128::from(self.cap) * u128::from(MEM_CAP_RUNAWAY_PCT) {
            return true;
        }
        if mem <= self.cap {
            self.over = 0;
            self.first_over_ms = None;
            return false;
        }
        let first = *self.first_over_ms.get_or_insert(at_ms);
        self.over = self.over.saturating_add(1);
        self.over >= MEM_CAP_CONSECUTIVE && at_ms.saturating_sub(first) >= MEM_CAP_MIN_OVER_MS
    }
}

/// Live working-set readings a job needs before its working-set peak is
/// reported (k2-node-proto `results::MIN_WORKING_SAMPLES`).
pub use k2_node_proto::results::MIN_WORKING_SAMPLES;

/// A cgroup v2 `memory.stat` → the job's working set: what the kernel
/// can't drop without killing or swapping something. The sum of `anon`,
/// `shmem` (tmpfs and shared memory: counted in `file`, but it can't be
/// dropped), `slab_unreclaimable`, `kernel_stack` and `pagetables`. Left
/// out: the rest of `file` (the page cache) and `slab_reclaimable`
/// (dentries and inodes). `None` without an `anon` line (not a cgroup v2
/// `memory.stat`).
pub fn parse_memory_stat(text: &str) -> Option<u64> {
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).and_then(|v| v.strip_prefix(' '))).and_then(|v| v.trim().parse::<u64>().ok());
    let anon = get("anon")?;
    let rest = ["shmem", "slab_unreclaimable", "kernel_stack", "pagetables"].iter().filter_map(|k| get(k)).fold(0u64, u64::saturating_add);
    Some(anon.saturating_add(rest))
}

/// A job's `MemoryHigh` / `memory.high` for its hard limit `max`: 90% of
/// it, in bytes, rounded down. The kernel starts reclaiming (the page
/// cache first) there, before the hard limit's OOM kill.
pub fn memory_high(max: u64) -> u64 {
    (u128::from(max) * 9 / 10) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    /// One reading over the cap (the kills on a 12 GB Mac mini: 12.4G and
    /// 12.7G of 12.0G, each on a single reading) never ends a job; three
    /// in a row do, and one under the cap starts the count over.
    #[test]
    fn one_reading_over_the_cap_never_ends_a_job() {
        let cap = 12 * GIB;
        let mut w = MemCapWatch::new(cap);
        assert!(!w.fold(1_000, cap + cap / 30), "the first reading over the cap");
        assert!(!w.fold(2_000, cap - 1), "back under: the count starts over");
        assert!(!w.fold(3_000, cap + cap / 20));
        assert!(!w.fold(4_000, cap + cap / 20), "two in a row");
        assert!(!w.fold(5_000, cap), "at the cap is not over it");
        // Just under the runaway line (150%) is still one reading.
        assert!(!w.fold(6_000, cap * 3 / 2 - 1), "149.99%: one reading");
        assert!(!w.fold(7_000, cap / 2));
    }

    /// A clear runaway, one reading at or above 150% of the cap, ends the
    /// job at once, whatever came before.
    #[test]
    fn a_runaway_reading_ends_the_job_at_once() {
        let cap = 12 * GIB;
        assert!(MemCapWatch::new(cap).fold(1_000, cap * 3 / 2), "exactly 150%");
        assert!(MemCapWatch::new(cap).fold(1_000, 3 * cap));
        assert!(MemCapWatch::new(cap).fold(0, u64::MAX), "no overflow");
        let mut w = MemCapWatch::new(cap);
        assert!(!w.fold(1_000, cap + cap / 5), "120%: one reading, not a runaway");
        assert!(w.fold(1_250, 2 * cap), "200% on the next reading");
        assert_eq!(MEM_CAP_RUNAWAY_PCT, 150);
    }

    /// A real overrun ends the job on its third reading in a row (~2 s).
    #[test]
    fn a_sustained_overrun_still_ends_the_job() {
        let cap = 6 * GIB;
        let mut w = MemCapWatch::new(cap);
        assert!(!w.fold(10_000, cap + GIB / 10));
        assert!(!w.fold(11_000, cap + GIB / 10));
        assert!(w.fold(12_000, cap + GIB / 10), "three readings over, 2 s apart");
        // And it keeps saying so.
        assert!(w.fold(13_000, cap + GIB));
    }

    /// A short reading cadence (250 ms) waits as long as the 1 s one does:
    /// three readings in half a second are not enough.
    #[test]
    fn a_fast_cadence_waits_the_same_time() {
        let cap = 2 * GIB;
        let mut w = MemCapWatch::new(cap);
        let mut ended_at = None;
        for i in 0..20u64 {
            if w.fold(i * 250, cap + 1) {
                ended_at = Some(i * 250);
                break;
            }
        }
        assert_eq!(ended_at, Some(MEM_CAP_MIN_OVER_MS), "ends at 1.5 s over, not at the third reading (500 ms)");
    }

    /// The working set leaves the page cache out: 2 GiB anon + 100 MiB
    /// shmem + 50 MiB unreclaimable slab, with 10 GiB of file cache and
    /// 1 GiB of reclaimable slab, is 2.15 GiB.
    #[test]
    fn the_working_set_leaves_the_page_cache_out() {
        let mib = 1u64 << 20;
        let text = format!(
            "anon {}\nfile {}\nkernel {}\nkernel_stack 0\npagetables 0\nsec_pagetables 0\npercpu 0\nsock 0\nvmalloc 0\nshmem {}\nfile_mapped 0\nfile_dirty 0\nslab_reclaimable {}\nslab_unreclaimable {}\nslab {}\nanon_thp 0\n",
            2 * GIB,
            10 * GIB,
            1100 * mib,
            100 * mib,
            GIB,
            50 * mib,
            GIB + 50 * mib,
        );
        assert_eq!(parse_memory_stat(&text), Some(2 * GIB + 150 * mib));
        let with_stacks = text.replace("kernel_stack 0", "kernel_stack 4096").replace("pagetables 0\nsec", "pagetables 8192\nsec");
        assert_eq!(parse_memory_stat(&with_stacks), Some(2 * GIB + 150 * mib + 4096 + 8192));
        // `anon_thp` and `file_mapped` are other lines, not `anon` / `file`.
        assert_eq!(parse_memory_stat("anon_thp 5\nshmem 7\n"), None, "no anon line: not a working set");
        assert_eq!(parse_memory_stat(""), None);
        assert_eq!(parse_memory_stat("anon 10\n"), Some(10), "an older kernel's short file");
    }

    /// 90% of the hard limit, in bytes: never systemd's `90%` (of the
    /// host's RAM).
    #[test]
    fn memory_high_is_ninety_percent_in_bytes() {
        assert_eq!(memory_high(2 * GIB), 1_932_735_283);
        assert_eq!(memory_high(10), 9);
        assert_eq!(memory_high(u64::MAX), (u128::from(u64::MAX) * 9 / 10) as u64, "no overflow");
        assert_eq!(memory_high(0), 0);
    }
}
