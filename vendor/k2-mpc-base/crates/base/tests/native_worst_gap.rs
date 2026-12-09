//! A native doc's live memory at the worst gap between two cuts, against the memory bar of
//! record (live memory at most the same doc on the standard engine plus 1 MiB, at every size).
//!
//! In single-replica mode the engine doesn't compact between checkpoints, so a native doc's
//! graph grows from one cut to the next. The kit cuts on its cadence (`Config::native_cut_cadence`,
//! `CutCadence::BETA`) through the host-wide cut queue: a doc due by the cadence is cut only when
//! the host is idle; one forced (twice the cadence) is cut while editing goes on. The worst gap
//! is a host that is never idle: every cut is a forced one, `2 * every(n)` changes after the one
//! before. The row drives that host through the public session API (a native doc and the same
//! edits on a standard doc, each in its own store), ticking after every edit with no idle time
//! (and the clock moved past each cut's duty gap, so a forced cut runs as soon as it is due), and
//! measures, by this binary's counting allocator, the process's live heap: for the native doc,
//! the highest it reaches during the edits of the first whole gap after `n` changes (each edit's
//! own transient included, the cut ticks themselves not: a cut's transient is printed beside);
//! for the standard doc, the highest it reaches over the same edits. Both are counted from the
//! process's live heap before the doc's store is opened. Deterministic: allocation counts, no
//! timing; one thread allocates (the row takes [`LOCK`]).
//!
//! - `a_native_docs_worst_gap_stays_within_the_memory_bar`: at `WG_CHANGES` changes (default
//!   1,000, where `every` is the cadence's floor), the gap is a forced cut's, within
//!   `2 * every(n)` changes, and the native peak is within the standard doc's plus 1 MiB.
//!   Run larger on a node: `WG_CHANGES=6000` and up reaches the cadence's ceiling (the largest
//!   gap, 400 changes), in release: `cargo test --release -p k2-mpc-base --features native
//!   --test native_worst_gap -- --nocapture`. Each run prints one `WORST-GAP` line.
//!
//! Plant: feature `planted-forced-waits-for-idle` (a forced cut waits for idle like any other,
//! the cut queue's `forced-waits-for-idle` built in, since this binary links the kit's lib
//! outside its test build): with no idle time no cut comes, caught at the row's gap assert.
//!
//! The kit's lib denies unsafe code; an allocator needs it, so it lives here, in its own test
//! binary, as `tests/structured_mem.rs`'s does.

#![cfg(feature = "native")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use k2_mpc_base::session::{
    AuditEvent, Config, CutCadence, DocEngine, Host, NativeCutOutcome, NativeCutWhy, OpenOptions,
    Participant, ParticipantKind, Rights, SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::Edit;

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

/// The system allocator, with the process's live heap bytes and their high-water mark.
struct Counting;

fn grew(n: usize) {
    let live = LIVE.fetch_add(n as isize, Ordering::Relaxed) + n as isize;
    PEAK.fetch_max(live, Ordering::Relaxed);
}

fn shrank(n: usize) {
    LIVE.fetch_sub(n as isize, Ordering::Relaxed);
}

// SAFETY: every call is the system allocator's own; the counts are atomics, which never allocate
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            grew(l.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = System.alloc_zeroed(l);
        if !p.is_null() {
            grew(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        shrank(l.size());
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = System.realloc(p, l, new);
        if !q.is_null() {
            if new >= l.size() {
                grew(new - l.size());
            } else {
                shrank(l.size() - new);
            }
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The allocator counts the whole process: one row at a time.
static LOCK: Mutex<()> = Mutex::new(());

fn live() -> isize {
    LIVE.load(Ordering::SeqCst)
}

/// The high-water mark from now on: reset to the live heap, returned.
fn reset_peak() -> isize {
    let l = live();
    PEAK.store(l, Ordering::SeqCst);
    l
}

fn peak() -> isize {
    PEAK.load(Ordering::SeqCst)
}

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
/// The memory bar of record's fixed allowance over the standard engine.
const MIB: isize = 1 << 20;

/// The host: full rights, a clock the row moves.
struct H(AtomicU64);

impl Host for H {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::full()
    }
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn on_event(&self, _: &AuditEvent) {}
}

/// The host's keys for native docs: derived from the doc's id, so never another doc's.
struct Keys;

impl k2_mpc_base::session::NativeKeysFor for Keys {
    fn keys(&self, _: &DocKey, id: &k2_mpc_base::NativeDocId) -> Option<k2_mpc_base::NativeKeys> {
        let b = id.bytes();
        let (mut digest, mut secret) = ([7u8; 32], [9u8; 32]);
        digest[..24].copy_from_slice(&b);
        secret[8..].copy_from_slice(&b);
        Some(k2_mpc_base::NativeKeys::new(digest, secret))
    }
}

/// The doc's changes before the measured gap (`WG_CHANGES`, default 1,000).
fn changes() -> u64 {
    std::env::var("WG_CHANGES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1_000)
}

/// What one doc's run measured.
struct Run {
    /// The highest live heap during the measured window, above the heap before the store opened.
    peak: isize,
    /// The window's edits.
    edits: u64,
    /// Native only: the cuts before the window, and the measured gap's own cut.
    cuts_before: u64,
    gap_cut: Option<(u64, NativeCutWhy)>,
    /// Native only: the highest live heap during a cut tick, above the same base.
    cut_peak: isize,
    /// The most edits in a row with no cut, over the whole run (the doc's start included).
    longest: u64,
}

/// The `k`-th edit: one character at the end of the text, a newline every 60.
fn edit_at(k: u64, len: usize) -> Edit {
    Edit::Text {
        root: ROOT.to_owned(),
        hunks: vec![Hunk {
            start: len,
            end: len,
            insert: if k % 60 == 59 { "\n" } else { "a" }.to_owned(),
        }],
    }
}

/// Open a doc on `engine` in a fresh store and drive it: `n` changes (the seed's import
/// included), then the measured window: for the native doc, the edits from the first cut after
/// `n` changes to the cut after it (at most `limit` edits); for the standard doc, `window`
/// edits. A tick after every edit, with no idle time.
fn drive(engine: DocEngine, n: u64, window: Option<u64>, limit: u64) -> Run {
    let dir = std::env::temp_dir().join(format!(
        "k2mb-worst-gap-{}-{}",
        std::process::id(),
        if engine == DocEngine::Native {
            "native"
        } else {
            "standard"
        }
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let base = live();
    let store = Arc::new(DocStore::open(dir.join("d.redb")).unwrap());
    let host = Arc::new(H(AtomicU64::new(1_000_000)));
    let mut c = Config::default();
    c.edit_rate_per_s = 1 << 30;
    c.edit_burst = 1 << 30;
    c.idle_leave_ms = u64::MAX / 4;
    c.native_beta = true;
    let mgr = SessionManager::new(store.clone(), host.clone(), c).with_native_keys(Arc::new(Keys));
    let key = DocKey {
        space: "ws".into(),
        path: "gap.md".into(),
    };
    let opts = OpenOptions::new().engine(engine);
    let s = mgr
        .open_with(Arc::new(MD), &key, Some(b"x\n".as_slice()), &opts)
        .unwrap();
    let who = Participant::new("pat", "pat", "#2563eb", ParticipantKind::Person, "tab");
    let conn = s.join(who, Stay::Held).unwrap().conn;
    let mut len = 2usize;
    let mut k = 0u64;
    let mut cuts = 0u64;
    let cut_peak = std::cell::Cell::new(0isize);
    let (since, longest) = (std::cell::Cell::new(0u64), std::cell::Cell::new(0u64));
    // one edit, then its tick (no idle time: the tick's clock is the edit's); a cut moves the
    // clock past its duty gap so the next forced one runs as soon as it is due. Returns the
    // edit's own peak and the tick's cut, if any.
    let step = |k: &mut u64, len: &mut usize| -> (isize, Option<(u64, NativeCutWhy)>) {
        host.0.fetch_add(10, Ordering::SeqCst);
        reset_peak();
        s.edit(conn, vec![edit_at(*k, *len)], None)
            .expect("control: the edit lands");
        let edit_peak = peak() - base;
        *k += 1;
        *len += 1;
        reset_peak();
        let rep = mgr.tick().expect("control: the tick");
        let cut = rep.native_cuts.iter().find(|c| c.key == key).map(|c| {
            assert_eq!(
                c.outcome,
                NativeCutOutcome::Done,
                "control: the cut is done"
            );
            (c.tail, c.why)
        });
        if cut.is_some() {
            cut_peak.set(cut_peak.get().max(peak() - base));
            host.0.fetch_add(1_000_000, Ordering::SeqCst);
            since.set(0);
        } else {
            since.set(since.get() + 1);
            longest.set(longest.get().max(since.get()));
        }
        (edit_peak, cut)
    };
    // the build-up: the seed's import is the doc's first change
    while k + 1 < n {
        if step(&mut k, &mut len).1.is_some() {
            cuts += 1;
        }
    }
    let run = match window {
        // the standard doc: the same number of edits as the native doc's window
        Some(w) => {
            let mut top = 0isize;
            for _ in 0..w {
                top = top.max(step(&mut k, &mut len).0);
            }
            Run {
                peak: top,
                edits: w,
                cuts_before: cuts,
                gap_cut: None,
                cut_peak: cut_peak.get(),
                longest: longest.get(),
            }
        }
        // the native doc: to the next cut, then the whole gap to the cut after it
        None => {
            let mut guard = 0u64;
            while guard < limit {
                guard += 1;
                if step(&mut k, &mut len).1.is_some() {
                    cuts += 1;
                    break;
                }
            }
            let mut top = 0isize;
            let mut edits = 0u64;
            let mut gap_cut = None;
            while edits < limit {
                let (p, cut) = step(&mut k, &mut len);
                top = top.max(p);
                edits += 1;
                if cut.is_some() {
                    gap_cut = cut;
                    break;
                }
            }
            Run {
                peak: top,
                edits,
                cuts_before: cuts,
                gap_cut,
                cut_peak: cut_peak.get(),
                longest: longest.get(),
            }
        }
    };
    drop(s);
    drop(mgr);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
    run
}

#[test]
fn a_native_docs_worst_gap_stays_within_the_memory_bar() {
    let _l = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let n = changes();
    let cadence = CutCadence::BETA;
    // the gap the cadence allows a never-idle host: twice its count at the doc's size then
    let every = cadence.every(n);
    let allowed = 2 * cadence.every(n + 4 * every);
    let limit = 4 * allowed + 100;
    let native = drive(DocEngine::Native, n, None, limit);
    println!(
        "WORST-GAP n={n} every={every} allowed={allowed} cuts_before={} longest_uncut={} gap_edits={} gap_cut={:?} native_peak={} cut_peak={}",
        native.cuts_before, native.longest, native.edits, native.gap_cut, native.peak, native.cut_peak
    );
    assert!(
        native.longest < allowed,
        "row: a forced cut came within {allowed} changes of the one before, all run long (the \
         longest stretch with no cut: {} edits)",
        native.longest
    );
    assert!(
        native.cuts_before > 0,
        "control: the build-up cut the doc ({} cuts)",
        native.cuts_before
    );
    let Some((tail, why)) = native.gap_cut else {
        panic!(
            "row: a forced cut came within {allowed} changes of the one before (none in {} edits)",
            native.edits
        )
    };
    assert!(
        native.edits > 0 && tail <= allowed,
        "row: a forced cut came within {allowed} changes of the one before (tail {tail})"
    );
    assert_eq!(
        why,
        NativeCutWhy::Forced,
        "row: the gap's cut is a forced one (a never-idle host)"
    );
    let standard = drive(DocEngine::Standard, n, Some(native.edits), limit);
    println!(
        "WORST-GAP n={n} standard_peak={} native_peak={} bar={} native_minus_standard={}",
        standard.peak,
        native.peak,
        standard.peak + MIB,
        native.peak - standard.peak
    );
    assert!(
        standard.peak > 0,
        "premise: the standard doc's run was counted"
    );
    assert!(
        native.peak <= standard.peak + MIB,
        "row: the native doc's worst-gap peak ({} B) is within the standard doc's ({} B) plus 1 MiB",
        native.peak,
        standard.peak
    );
}
