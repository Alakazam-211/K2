//! A measurement of a live workbook's costs through the kit's session, on this
//! shape: 4 sheets of 750 rows by 6 columns (18,000 cells), every fourth cell a formula over
//! the cells above it. Heap live and peak after the open; `cell set` p50 and p99 by key and by
//! A1; one-row `rows insert` in the middle of a sheet and `rows delete`; a read of a whole sheet
//! (`rows`, the position walk); the view index (first build, unchanged, after a change); a
//! change frame's bytes; the write-back (the splice through the carrier and its pairing) of
//! everything above, then of 1, 10 and 100 changed rows.
//!
//! A measurement, not a row: run it on a node in a release build,
//! `cargo test --release -p k2-mpc-xlsx --test live_costs -- --ignored --nocapture`;
//! `COSTS_ROWS=N` measures N rows a sheet instead of 750. Heap is counted by this test
//! binary's own allocator.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

mod support;

use k2_mpc_base::session::{WatchFrame, WatchOptions, KEYED_WATCH_FEATURE};
use k2_mpc_xlsx::addr::col_letters;
use k2_mpc_xlsx::live::import;
use k2_mpc_xlsx::XlsxLimits;
use support::live::{fx, run, run_based, stdout};
use support::{fcell, num, row, Book, SheetSpec};

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is forwarded to the system allocator unchanged; only counters are added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            let now = LIVE.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l);
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = System.realloc(p, l, new);
        if !q.is_null() {
            if new >= l.size() {
                let now = LIVE.fetch_add(new - l.size(), Ordering::Relaxed) + (new - l.size());
                PEAK.fetch_max(now, Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(l.size() - new, Ordering::Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const SHEETS: u32 = 4;
const COLS: u32 = 6;

fn rows_per_sheet() -> u32 {
    std::env::var("COSTS_ROWS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(750)
}

/// The measured workbook: every fourth cell (by its place in the sheet) a formula summing the cells
/// above it in its column, the others numbers.
fn workbook(rows: u32) -> Vec<u8> {
    let sheet = |_: u32| -> String {
        (1..=rows)
            .map(|r| {
                let cells: Vec<String> = (1..=COLS)
                    .map(|c| {
                        let at = format!("{}{r}", col_letters(c));
                        if r > 1 && ((r - 1) * COLS + c).is_multiple_of(4) {
                            let l = col_letters(c);
                            fcell(&at, &format!("SUM({l}1:{l}{})", r - 1), "0")
                        } else {
                            num(&at, &(r * 10 + c).to_string())
                        }
                    })
                    .collect();
                row(r, &cells)
            })
            .collect()
    };
    Book::new(
        (1..=SHEETS)
            .map(|i| SheetSpec::new(&format!("S{i}"), i, &sheet(i)))
            .collect(),
    )
    .bytes()
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(f64::total_cmp);
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i]
}

fn mib(b: usize) -> f64 {
    b as f64 / (1024.0 * 1024.0)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
#[ignore = "a measurement (release build, on a node): scripts/measure.sh runs it"]
fn live_workbook_costs() {
    let rows = rows_per_sheet();
    let bytes = workbook(rows);
    let imp = import(&bytes, &XlsxLimits::default()).expect("the workbook imports");
    let entries = imp.entries();
    let cells = rows * COLS * SHEETS;
    println!(
        "costs: {SHEETS} sheets x {rows} rows x {COLS} columns = {cells} cells, {} formulas, {entries} elements and fields, file {} bytes",
        imp.stats.formulas,
        bytes.len()
    );
    drop(imp);
    let f = fx("costs", |c| c.keyed_max_entries = 10_000_000);
    f.write(&bytes);
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let t = Instant::now();
    let s = f.open();
    let open_ms = ms(t);
    let a = f.agent(&s, "atlas");
    let p = f.person(&s);
    println!(
        "costs: open live {open_ms:.1} ms, heap after open {:.1} MiB over the baseline (peak {:.1} MiB)",
        mib(LIVE.load(Ordering::Relaxed).saturating_sub(base)),
        mib(PEAK.load(Ordering::Relaxed).saturating_sub(base))
    );
    // cell set by key (a value) and by A1, each 500 calls, each on its own base
    let mut by_key = Vec::new();
    let mut by_a1 = Vec::new();
    for i in 0..500u32 {
        let sheet = 1 + i % SHEETS;
        let r = 2 + (i * 7) % (rows - 1);
        let c = 1 + (i * 5) % COLS;
        // the import keyed row r as r<r> and column c as c<c> (dense data)
        let call = [
            "cell".to_owned(),
            "set".to_owned(),
            format!("@sheet:{sheet}/row:r{r}/col:c{c}"),
            "--value".to_owned(),
            (i * 3).to_string(),
        ];
        let call: Vec<&str> = call.iter().map(String::as_str).collect();
        let t = Instant::now();
        let o = run_based(&s, a, &call).expect("cell set by key");
        by_key.push(ms(t));
        assert_eq!(o.exit, 0, "{}", stdout(&o));
        let at = format!("{}{r}", col_letters(c));
        let sh = format!("@sheet:{sheet}");
        let v = (i * 3 + 1).to_string();
        let t = Instant::now();
        let o = run_based(&s, a, &["cell", "set", &sh, &at, "--value", &v]).expect("by A1");
        by_a1.push(ms(t));
        assert_eq!(o.exit, 0, "{}", stdout(&o));
    }
    println!(
        "costs: cell set by key, 500 calls: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms",
        pct(&mut by_key, 0.5),
        pct(&mut by_key, 0.99),
        pct(&mut by_key, 1.0)
    );
    println!(
        "costs: cell set by A1 (the structure facet checked at the base), 500 calls: p50 {:.3} ms, p99 {:.3} ms, max {:.3} ms",
        pct(&mut by_a1, 0.5),
        pct(&mut by_a1, 0.99),
        pct(&mut by_a1, 1.0)
    );
    // a whole sheet read: the position walk and every cell
    let mut read = Vec::new();
    for i in 0..20u32 {
        let span = format!("1:{rows}");
        let sh = format!("@sheet:{}", 1 + i % SHEETS);
        let t = Instant::now();
        let o = run(&s, p, &["rows", &sh, &span]).expect("rows");
        read.push(ms(t));
        assert_eq!(o.exit, 0, "{}", stdout(&o));
    }
    println!(
        "costs: rows of a whole sheet ({} cells), 20 calls: p50 {:.3} ms, p99 {:.3} ms",
        rows * COLS,
        pct(&mut read, 0.5),
        pct(&mut read, 0.99)
    );
    // the view index
    let t = Instant::now();
    s.view_index(p).expect("the view index").expect("an index");
    let first = ms(t);
    let mut same = Vec::new();
    for _ in 0..20 {
        let t = Instant::now();
        s.view_index(p).expect("the view index");
        same.push(ms(t));
    }
    run_based(&s, a, &["cell", "set", "@sheet:1", "A2", "--value", "1"]).expect("a change");
    let t = Instant::now();
    s.view_index(p).expect("the view index");
    let changed = ms(t);
    println!(
        "costs: view index: first {first:.1} ms, unchanged p50 {:.3} ms, after a change {changed:.1} ms",
        pct(&mut same, 0.5)
    );
    // one change frame's bytes
    let mut w = s
        .watch_keyed(p, &WatchOptions::new(&[KEYED_WATCH_FEATURE]))
        .expect("a watch")
        .expect("watchable");
    s.watch_snapshot(&mut w).expect("the snapshot");
    run_based(&s, a, &["cell", "set", "@sheet:1", "B2", "--value", "77"]).expect("a change");
    let frames = w.try_frames();
    let bytes_of: usize = frames
        .iter()
        .filter(|fr| matches!(fr, WatchFrame::Change(_)))
        .map(|fr| fr.to_json().len())
        .sum();
    println!("costs: one cell set's change frame on the wire: {bytes_of} bytes of JSON");
    // rows insert in the middle, then (on another sheet) rows delete
    let mid = (rows / 2).to_string();
    let mut ins = Vec::new();
    for _ in 0..50 {
        let t = Instant::now();
        let o = run_based(&s, a, &["rows", "insert", "@sheet:2", &mid]).expect("rows insert");
        ins.push(ms(t));
        assert_eq!(o.exit, 0, "{}", stdout(&o));
    }
    let mut del = Vec::new();
    for _ in 0..50 {
        let t = Instant::now();
        let o = run_based(&s, a, &["rows", "delete", "@sheet:3", &mid]).expect("rows delete");
        del.push(ms(t));
        assert_eq!(o.exit, 0, "{}", stdout(&o));
    }
    println!(
        "costs: rows insert of one row mid-sheet, 50 calls: p50 {:.3} ms, p99 {:.3} ms",
        pct(&mut ins, 0.5),
        pct(&mut ins, 0.99)
    );
    println!(
        "costs: rows delete of one row mid-sheet (range ends over it rewritten), 50 calls: p50 {:.3} ms, p99 {:.3} ms",
        pct(&mut del, 0.5),
        pct(&mut del, 0.99)
    );
    // write-back: everything above at once, then 1, 10 and 100 changed rows
    let t = Instant::now();
    let o = s.flush(p).expect("the flush");
    println!(
        "costs: write-back of everything above (1,001 cell sets, 50 row inserts, 50 row deletes): {:.1} ms, written {}, file {} bytes",
        ms(t),
        o.written,
        f.bytes().len()
    );
    for k in [1u32, 10, 100] {
        for j in 0..k {
            let at = format!("@sheet:4/row:r{}/col:c1", 2 + j);
            let v = (k * 1000 + j).to_string();
            let o = run_based(&s, a, &["cell", "set", &at, "--value", &v]).expect("cell set");
            assert_eq!(o.exit, 0, "{}", stdout(&o));
        }
        let t = Instant::now();
        let o = s.flush(p).expect("the flush");
        println!(
            "costs: write-back of {k} changed rows: {:.1} ms, written {}",
            ms(t),
            o.written
        );
    }
    println!(
        "costs: heap now {:.1} MiB over the baseline (peak {:.1} MiB)",
        mib(LIVE.load(Ordering::Relaxed).saturating_sub(base)),
        mib(PEAK.load(Ordering::Relaxed).saturating_sub(base))
    );
}
