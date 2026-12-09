//! A native doc's cut and the store's page buffers (`store/native_cut.rs`, v0.24): the cut
//! drops its old generation's records, and trims the log, key by key in its one transaction,
//! so it allocates at most one store page buffer per record it drops. Before, the store
//! library's `retain_in` copied a page for every row it deleted, even one the cut's own
//! transaction had already copied: about two page buffers per row, which the store's cache
//! then held.
//!
//! Counted by this binary's allocator: the store library (redb) keeps a page it reads or
//! writes as an `Arc<[u8]>` of whole 4 KiB pages, an allocation of 4096 k + 16 bytes, and this
//! allocator counts those the counting thread allocates while it counts (other threads, and
//! the rest of the time, aren't counted). The kit's lib denies unsafe code; an allocator needs
//! it, so it lives here, in its own test binary, as `tests/structured_mem.rs`'s does.
//!
//! Plant: feature `planted-cut-uses-retain` (the cut deletes with `retain_in`, as before)
//! fails the row at its bound, caught alone in the plants part.

#![cfg(feature = "native")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use k2_mpc_base::session::{
    AuditEvent, Config, DocEngine, Host, NativeCutOutcome, NativeCutWhy, OpenOptions, Participant,
    ParticipantKind, Rights, SessionManager, Stay, TextFilePack,
};
use k2_mpc_base::store::{DocKey, DocStore};
use k2_mpc_base::text::diff::Hunk;
use k2_mpc_base::Edit;

/// The store library's page size (its default, and the kit's).
const PAGE: usize = 4096;
/// An `Arc<[u8]>`'s two counts, before its bytes.
const ARC_HEAD: usize = 16;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static PAGE_BUFFERS: Cell<u64> = const { Cell::new(0) };
}

/// The system allocator, with the counting thread's store page buffers counted beside it.
struct PageCounting;

fn note(size: usize) {
    if size >= PAGE + ARC_HEAD && (size - ARC_HEAD) % PAGE == 0 {
        // `try_with`: an allocation while the thread's locals are torn down isn't counted
        if COUNTING.try_with(Cell::get).unwrap_or(false) {
            let _ = PAGE_BUFFERS.try_with(|n| n.set(n.get() + 1));
        }
    }
}

// SAFETY: every call is the system allocator's own; the count reads only the size
unsafe impl GlobalAlloc for PageCounting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note(l.size());
        System.alloc(l)
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        note(l.size());
        System.alloc_zeroed(l)
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        System.realloc(p, l, new_size)
    }
}

#[global_allocator]
static A: PageCounting = PageCounting;

/// Run `f`, counting the store page buffers this thread allocates meanwhile.
fn count_page_buffers<R>(f: impl FnOnce() -> R) -> (R, u64) {
    PAGE_BUFFERS.with(|n| n.set(0));
    COUNTING.with(|c| c.set(true));
    let r = f();
    COUNTING.with(|c| c.set(false));
    (r, PAGE_BUFFERS.with(Cell::get))
}

const MD: TextFilePack = TextFilePack::new("markdown", 16 << 20);
const ROOT: &str = TextFilePack::ROOT;
/// The person's one-character edits, each its own change: past the log rows a cut keeps, so
/// the cut trims the log as well as dropping the old generation.
const EDITS: u64 = 1_500;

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

/// A native doc takes [`EDITS`] changes with no cut between (no tick runs), then the host
/// closes it, which cuts it (the tick after the close reports the cut). The old generation the
/// cut drops holds each change's record and its S record (single-writer mode): the seed's
/// import (a change) and the row's edits, `2 x (EDITS + 1)` records, beside the cut's own few.
/// Counted on the closing thread (the close and that tick), the cut allocates at most a page
/// buffer per record it drops.
#[test]
fn a_native_cut_allocates_at_most_a_page_buffer_per_record_it_drops() {
    let dir = std::env::temp_dir().join(format!("k2mb-native-cut-pages-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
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
        path: "pages.md".into(),
    };
    let opts = OpenOptions::new().engine(DocEngine::Native);
    let s = mgr
        .open_with(Arc::new(MD), &key, Some(b"x\n".as_slice()), &opts)
        .unwrap();
    let who = Participant::new("pat", "pat", "#2563eb", ParticipantKind::Person, "tab");
    let conn = s.join(who, Stay::Held).unwrap().conn;
    for k in 0..EDITS {
        host.0.fetch_add(10, Ordering::SeqCst);
        let at = usize::try_from(k).unwrap();
        s.edit(
            conn,
            vec![Edit::Text {
                root: ROOT.to_owned(),
                hunks: vec![Hunk {
                    start: at,
                    end: at,
                    insert: "a".to_owned(),
                }],
            }],
            None,
        )
        .expect("control: the edit lands");
    }
    drop(s);
    // the close cuts the doc; the tick after it reports the cut (both on this thread, counted)
    let ((closed, rep), buffers) = count_page_buffers(|| {
        let closed = mgr.close(&key, "row");
        host.0.fetch_add(2_000, Ordering::SeqCst);
        (closed, mgr.tick())
    });
    assert!(closed.unwrap(), "control: the host closed the doc");
    let rep = rep.unwrap();
    let cut = rep
        .native_cuts
        .iter()
        .find(|c| c.key == key)
        .unwrap_or_else(|| panic!("control: the close cut the doc: {:?}", rep.native_cuts));
    // the old generation the cut drops: each change's record and its S record, the doc's import
    // of its seed (one change) and the row's edits; the cut's own few records beside them make
    // the rows it deletes more, never fewer (and the log rows it trims more again). Measured at
    // this shape (a build node, 3,002 records): deleting with `retain_in` allocated 8,490 page buffers
    // (about 2.8 per record dropped: a leaf copy per deleted key, and the pages above it), key
    // by key 1,632 (about 0.5: redb's `remove` still allocates about one buffer per two deleted
    // rows, so a bound by pages touched would fail this cut). One per record sits between them.
    let bound = 2 * cut.tail;
    println!(
        "CUT-PAGES edits={EDITS} tail={} why={:?} outcome={:?} records_dropped_at_least={bound} page_buffers={buffers} bound={bound}",
        cut.tail, cut.why, cut.outcome
    );
    assert_eq!(
        (cut.why, cut.outcome),
        (NativeCutWhy::Unload, NativeCutOutcome::Done),
        "control: the close's cut, done"
    );
    assert_eq!(
        cut.tail,
        EDITS + 1,
        "control: the cut's changes: the seed's import and the row's edits"
    );
    assert!(buffers > 0, "control: the close's cut was counted");
    assert!(
        buffers <= bound,
        "row: a native cut allocates at most a page buffer per record it drops: {buffers} > {bound}"
    );
    mgr.release().unwrap();
    drop(mgr);
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
}
