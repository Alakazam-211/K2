//! The kit memory rows' large-paste case (the engine-switch checklist), on the counting
//! allocator (`alloc.rs`). One arm per process, so each peak is its own:
//!
//!   k2-mpc-perf pastemem --engine native|yrs --case paste|outside [--mib 1] [--work DIR]
//!     [--plant ceiling]
//!
//! - `paste`: a local paste of `--mib` MiB at the end of a small doc, through the kit's edit
//!   path (`Session::edit`, one Text hunk), then the write-back (a tick past the quiet time).
//! - `outside`: `write --base` of the file with `--mib` MiB added at its end
//!   (`Session::write_base` on the version read), then the write-back.
//!
//! Each arm prints, from a base taken after the allocator's release and a settle (the paste's
//! text already built, so it is not counted): the counted peak and the counted bytes after the
//! kit's release (requested bytes, `alloc.rs`; the write-back's tick runs
//! `release_after_write`), and beside them the peak RSS between releases (`VmHWM`, reset through
//! `/proc/self/clear_refs` at the base) and the RSS after the release, each as B per pasted
//! char. The host allocator's readings (mimalloc) are a measurement branch's, not this build's.
//!
//! **The ceiling (native, counted peak, B per pasted char; written before the first run).**
//! The engine's text path holds 7.00 counted B/char for a paste, pinned by its own ceiling row
//! at 7.25. On top of it, the kit's own copies of the pasted text that can be live at once,
//! one byte per char each, every one counted even where it may not overlap another:
//!   - the hunk's insert after the pack's normalisation (`normalize`: a borrow when nothing
//!     changes, a new String when it does): 1;
//!   - the change record in the store (redb's copy of the value into its dirty page, and the
//!     page's own buffer): 2;
//!   - the write-back: the doc's text read out (1), the file bytes the pack renders (1) and
//!     the synced bytes the disk replica keeps for the three-way ingest (1): 3.
//!   So a paste: 7.25 + 1 + 2 + 3 = **13.25 B/char**.
//!   An outside save adds the three-way merge's own: each side's line slices (16 B per line,
//!   about 64 chars a line here, so 0.25 a side, 0.5 for two) and the merged hunk's insert
//!   (1): 13.25 + 0.5 + 1 = **14.75 B/char**.
//! The Yrs arms print beside it and assert nothing (the ceiling is the native text path's).
//! `--plant ceiling` lowers the ceiling to 6.90, under the engine's own 7.00: the arm must
//! red, alone, at the ceiling's assert.
//!
//! **The ratchet.** If the engine's text path needs less per char, the native ceilings come down
//! by the drop the engine's pinned row measures (each ceiling's arithmetic restated with the new
//! engine term).

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use k2_mpc_base::session::{
    Config, OpenOptions, Participant, ParticipantKind, Session, SessionManager, Stay,
    TextFilePack, WriteOutcome,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::Edit;

use crate::{alloc, die, Args, PerfHost, ROOT};

/// The ceilings (native, counted peak B per pasted char), as the module docs derive them.
const CEILING_PASTE: f64 = 13.25;
const CEILING_OUTSIDE: f64 = 14.75;
/// The plant's ceiling: under the engine's own 7.00 B/char, so under any honest measure.
const CEILING_PLANT: f64 = 6.90;
/// The doc before the paste: 64 lines.
const BASE_LINES: usize = 64;
const CLOCK0: u64 = 1_000_000;

/// glibc's trim of the allocator's free pages (the kit's own release on Linux); none elsewhere.
fn release_free() -> &'static str {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: glibc's trim touches only the allocator's state
        unsafe { malloc_trim(0) };
        "malloc_trim(0)"
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    "none"
}

/// An idle wait (50 ms; the allocator settles), then a small
/// allocation as the kick.
fn settle() {
    std::thread::sleep(Duration::from_millis(50));
    drop(std::hint::black_box(vec![7u8; 64]));
}

/// `VmRSS` and `VmHWM` in KiB (Linux).
fn rss() -> (u64, u64) {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let get = |k: &str| {
        s.lines()
            .find_map(|l| l.strip_prefix(k))
            .and_then(|r| r.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    (get("VmRSS:"), get("VmHWM:"))
}

/// Reset the peak RSS to the RSS now (`clear_refs` 5; Linux 4.0 on).
fn reset_hwm() -> bool {
    std::fs::write("/proc/self/clear_refs", b"5").is_ok()
}

#[cfg(feature = "native")]
struct Keys;

#[cfg(feature = "native")]
impl k2_mpc_base::session::NativeKeysFor for Keys {
    fn keys(
        &self,
        _doc: &DocKey,
        id: &k2_mpc_base::NativeDocId,
    ) -> Option<k2_mpc_base::NativeKeys> {
        let fill = |label: u8| {
            let mut out = [label; 32];
            for (i, b) in id.bytes().iter().enumerate() {
                out[i % 32] ^= *b;
            }
            out
        };
        Some(k2_mpc_base::NativeKeys::new(fill(1), fill(2)))
    }
}

/// `n` bytes of text in lines of 64 (63 chars and a newline), each line distinct.
fn payload(n: usize) -> String {
    let mut s = String::with_capacity(n);
    let mut i = 0u64;
    while s.len() < n {
        let line = format!("pasted line {i:08} {}", "x".repeat(42));
        let line = &line[..63];
        let left = n - s.len();
        if left <= 64 {
            s.push_str(&"y".repeat(left - 1));
            s.push('\n');
        } else {
            s.push_str(line);
            s.push('\n');
        }
        i += 1;
    }
    s
}

fn open(mgr: &SessionManager, work: &Path, native: bool) -> Arc<Session> {
    #[allow(unused_mut)]
    let mut opts = OpenOptions::new();
    #[cfg(feature = "native")]
    if native {
        opts = opts.engine(k2_mpc_base::session::DocEngine::Native);
    }
    if native && !cfg!(feature = "native") {
        die("--engine native needs the native build");
    }
    mgr.open_file_with(
        Arc::new(TextFilePack::new("markdown", 16 << 20)),
        &DocKey {
            space: "ws".into(),
            path: "paste.md".into(),
        },
        &work.join("files").join("paste.md"),
        &work.join("files"),
        &opts,
    )
    .unwrap_or_else(|e| die(&format!("open: {e:?}")))
}

pub fn run(a: &Args) {
    let engine = a.s_or("engine", "native");
    let case = a.s_or("case", "paste");
    let mib = a.u("mib", 1);
    let plant = a.s_or("plant", "none");
    let native = match engine.as_str() {
        "native" => true,
        "yrs" => false,
        e => die(&format!("--engine native|yrs, got {e}")),
    };
    if case != "paste" && case != "outside" {
        die("--case paste|outside");
    }
    let work = std::path::PathBuf::from(a.s_or("work", "/tmp/pastemem"));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(work.join("files")).expect("work dir");
    let base_text: String = (0..BASE_LINES)
        .map(|i| format!("base line {i:04}\n"))
        .collect();
    std::fs::write(work.join("files").join("paste.md"), &base_text).expect("file");
    let host = Arc::new(PerfHost {
        now: AtomicU64::new(CLOCK0),
    });
    let store = Arc::new(
        DocStore::open(work.join("docs.redb")).unwrap_or_else(|e| die(&format!("store: {e:?}"))),
    );
    #[allow(unused_mut)]
    let mut config: Config = crate::config();
    #[cfg(feature = "native")]
    {
        config.native_beta = native;
    }
    let quiet = config.write_quiet_ms;
    #[allow(unused_mut)]
    let mut mgr = SessionManager::new(store, host.clone(), config);
    #[cfg(feature = "native")]
    if native {
        mgr = mgr.with_native_keys(Arc::new(Keys));
    }
    let s = open(&mgr, &work, native);
    let conn = s
        .join(
            Participant::new(
                "typist",
                "Typist",
                "#123456",
                ParticipantKind::Person,
                "tab",
            ),
            Stay::Held,
        )
        .unwrap_or_else(|e| die(&format!("join: {e:?}")))
        .conn;
    let advance = |ms: u64| host.now.fetch_add(ms, Ordering::SeqCst);
    advance(quiet + 1);
    mgr.tick().unwrap_or_else(|e| die(&format!("tick: {e:?}")));
    let read = s.read(conn).unwrap_or_else(|e| die(&format!("read: {e:?}")));
    let version = read.version;
    let live_len = read
        .text_by_root
        .iter()
        .find(|(r, _)| r == ROOT)
        .map_or(0, |(_, t)| t.len());
    drop(read);
    // the pasted text and the call's input, built before the base (the caller's, not counted)
    let chars = (mib as usize) << 20;
    let paste = payload(chars);
    let mut edits = Some(vec![Edit::Text {
        root: ROOT.into(),
        hunks: vec![Hunk {
            start: live_len,
            end: live_len,
            insert: paste.clone(),
        }],
    }]);
    let new_text = format!("{base_text}{paste}");
    drop(paste);
    if case == "outside" {
        edits = None;
    }
    // the base: released, settled, the peaks reset
    let released = release_free();
    settle();
    let (rss0, _) = rss();
    let hwm_reset = reset_hwm();
    let live0 = alloc::live();
    alloc::reset_peak();
    // the change
    match case.as_str() {
        "paste" => {
            s.edit(conn, edits.take().expect("the edit"), Some(version))
                .unwrap_or_else(|e| die(&format!("edit: {e:?}")));
        }
        _ => match s
            .write_base(conn, ROOT, version, &new_text)
            .unwrap_or_else(|e| die(&format!("write_base: {e:?}")))
        {
            WriteOutcome::Applied(_) => {}
            other => die(&format!("write_base not applied: {other:?}")),
        },
    }
    // the write-back (a tick past the quiet time); its tick runs the kit's release
    advance(quiet + 1);
    let rep = mgr.tick().unwrap_or_else(|e| die(&format!("tick: {e:?}")));
    let written = rep.written.len();
    let released_after = format!("{:?}", rep.memory_released_after_write);
    let (_, hwm) = rss();
    let counted_peak = alloc::peak();
    settle();
    let (rss_after, _) = rss();
    let live_after = alloc::live();
    drop(edits);
    drop(new_text);
    let per = |kib: u64| (kib as f64) * 1024.0 / chars as f64;
    let peak_rss_bpc = per(hwm.saturating_sub(rss0));
    let after_rss_bpc = per(rss_after.saturating_sub(rss0));
    let counted_peak_bpc = (counted_peak.saturating_sub(live0)) as f64 / chars as f64;
    let counted_after_bpc = (live_after as f64 - live0 as f64) / chars as f64;
    let file_len = std::fs::metadata(work.join("files").join("paste.md")).map_or(0, |m| m.len());
    println!(
        "PASTEMEM engine={engine} case={case} alloc=system+counting chars={chars} base_release={released} hwm_reset={hwm_reset} written={written} release_after_write={released_after} file_bytes={file_len} | counted_peak_B_per_char={counted_peak_bpc:.2} counted_after_B_per_char={counted_after_bpc:.2} | rss_base_kib={rss0} peak_rss_kib={hwm} rss_after_release_kib={rss_after} | peak_rss_B_per_char={peak_rss_bpc:.2} rss_after_release_B_per_char={after_rss_bpc:.2}"
    );
    if !hwm_reset {
        die("the peak RSS couldn't be reset (/proc/self/clear_refs)");
    }
    if written == 0 || file_len < chars as u64 {
        die(&format!("the write-back didn't happen (written {written}, file {file_len} bytes)"));
    }
    if native {
        let ceiling = match (plant.as_str(), case.as_str()) {
            ("ceiling", _) => CEILING_PLANT,
            (_, "paste") => CEILING_PASTE,
            _ => CEILING_OUTSIDE,
        };
        if counted_peak_bpc > ceiling {
            eprintln!(
                "PASTEMEM-CEILING RED engine={engine} case={case}: counted peak {counted_peak_bpc:.2} B/char over the ceiling {ceiling:.2} (plant {plant})"
            );
            std::process::exit(1);
        }
        println!(
            "PASTEMEM-CEILING GREEN engine={engine} case={case}: counted peak {counted_peak_bpc:.2} B/char <= {ceiling:.2} (plant {plant})"
        );
    }
}
