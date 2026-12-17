//! The Thread store when its disk fails and comes back, with the failure
//! injected under redb ([`TestDisk`]): the failed write is never there
//! after the reopen, there is one open file and one reopen at a time,
//! nobody waits, a damaged file is kept, and a run on a healthy disk opens
//! its file once.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

const TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("lines");

struct Rig {
    slot: StoreSlot,
    disk: Arc<TestDisk>,
    dir: PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Rig {
    fn new() -> Rig {
        let rig = Rig::unopened();
        rig.write("first", 100).expect("a healthy store takes a line");
        rig
    }

    fn unopened() -> Rig {
        let slot = StoreSlot::new(Duration::from_millis(50), Duration::from_millis(200));
        let disk = slot.test_disk();
        let dir = std::env::temp_dir().join(format!("k2-threads-disk-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Rig { slot, disk, dir }
    }

    fn path(&self) -> PathBuf {
        self.dir.join("k2-threads.redb")
    }

    fn write(&self, key: &str, bytes: usize) -> Result<(), String> {
        let db = self.slot.get(|| self.path())?;
        let txn = db.begin_write().map_err(|e| format!("write: {e}"))?;
        {
            let mut t = txn.open_table(TABLE).map_err(|e| format!("open: {e}"))?;
            t.insert(key, vec![7u8; bytes].as_slice()).map_err(|e| format!("insert: {e}"))?;
        }
        txn.commit().map_err(|e| format!("commit: {e}"))
    }

    fn keys(&self) -> Result<Vec<String>, String> {
        let db = self.slot.get(|| self.path())?;
        let txn = db.begin_read().map_err(|e| format!("read: {e}"))?;
        let t = txn.open_table(TABLE).map_err(|e| format!("open: {e}"))?;
        let mut out = Vec::new();
        for row in t.iter().map_err(|e| format!("iter: {e}"))? {
            out.push(row.map_err(|e| format!("row: {e}"))?.0.value().to_string());
        }
        Ok(out)
    }

    /// Write until the disk refuses; what was stored, and the refusal.
    fn fill(&self) -> (Vec<String>, String) {
        let mut stored = vec!["first".to_string()];
        for n in 0..10_000 {
            let key = format!("fill-{n:05}");
            match self.write(&key, 50_000) {
                Ok(()) => stored.push(key),
                Err(e) => return (stored, e),
            }
        }
        panic!("the full disk never refused a line");
    }

    fn until(&self, what: &str, mut ok: impl FnMut() -> bool) {
        let at = Instant::now();
        while !ok() {
            assert!(at.elapsed() < Duration::from_secs(20), "never: {what}; trouble {:?}", self.slot.trouble());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn opens(&self) -> usize {
        self.disk.opens.load(Ordering::Acquire)
    }
}

/// The store comes back by itself: refused with a plain answer while the
/// disk is full, reading and writing again once there is room, with no
/// call in between, every stored line there and the refused one not.
#[test]
fn a_full_disk_heals_by_itself_once_there_is_room() {
    let rig = Rig::new();
    assert_eq!(rig.slot.trouble(), None);
    rig.disk.set(DiskMode::Full);
    let (stored, first) = rig.fill();
    assert!(first.contains("No space left on device (os error 28)"), "{first}");
    assert!(first.contains("Nothing was saved"), "{first}");
    assert!(!first.contains("close and re-open the database"), "{first}");

    let trouble = rig.slot.trouble().expect("the store says it is in trouble");
    assert!(trouble.disk_full, "{trouble:?}");
    assert!(trouble.refusal().contains("the server's disk is full"), "{}", trouble.refusal());

    // A reopened file reads while the disk is still full, and the trouble
    // stays until a write works.
    rig.until("reads while full", || rig.keys().is_ok_and(|k| k == stored));
    assert!(rig.slot.trouble().is_some(), "no write has worked yet");

    rig.disk.set(DiskMode::Works);
    rig.until("the trouble ends with no traffic", || rig.slot.trouble().is_none());
    assert_eq!(rig.keys().expect("reads"), stored, "every stored line, and not the refused one");
    rig.write("after", 50_000).expect("writes");
    assert_eq!(rig.disk.most_open_files.load(Ordering::Acquire), 1, "never two open handles on the file");
}

/// The one failure after which every page of the commit is in the file:
/// the sync. The answer was an error, so the line must not be there.
#[test]
fn a_write_whose_sync_failed_is_not_there_after_the_reopen() {
    let rig = Rig::new();
    rig.write("second", 5_000).expect("healthy");
    rig.disk.set(DiskMode::SyncFails);
    let e = rig.write("refused", 5_000).expect_err("its sync failed");
    assert!(e.contains("Nothing was saved"), "{e}");
    rig.disk.set(DiskMode::Works);
    rig.until("healed", || rig.slot.trouble().is_none());
    assert_eq!(rig.keys().expect("reads"), ["first", "second"]);
    // The same line, sent again, is stored once.
    rig.write("refused", 5_000).expect("again");
    assert_eq!(rig.keys().expect("reads"), ["first", "refused", "second"]);
}

/// A disk so broken that the failed write can't be undone either: the
/// answer doesn't promise what it can't know.
#[test]
fn a_write_that_can_not_be_undone_says_so() {
    let rig = Rig::new();
    let db = rig.slot.get(|| rig.path()).expect("open");
    let txn = db.begin_write().expect("begin");
    {
        let mut t = txn.open_table(TABLE).expect("table");
        t.insert("unsure", [1u8; 100].as_slice()).expect("insert");
    }
    rig.disk.set(DiskMode::DiesAtSync);
    let e = txn.commit().expect_err("the disk is gone").to_string();
    assert!(e.contains("may or may not have been saved"), "{e}");
    assert!(!e.contains("Nothing was saved"), "{e}");
}

/// A call that was running when the disk failed gets redb's own words:
/// they are put plainly, and every other text is left as it is.
#[test]
fn redbs_advice_is_put_plainly() {
    let raw = "overlay get doc: Previous I/O error occurred. Please close and re-open the database.";
    let plain = plain_words(raw.into());
    assert!(plain.starts_with("overlay get doc: the server's disk failed a moment ago. Nothing was saved"), "{plain}");
    for other in ["The agent isn't running right now. Nothing was saved.", "missing addr"] {
        assert_eq!(plain_words(other.into()), other);
    }
}

/// A read meets the dying disk after the commit's header was written and
/// before its sync, and the commit can't be undone: the writer, which redb
/// tells only of an earlier error, is not promised that nothing was saved.
#[test]
fn a_commit_a_dying_read_could_not_undo_says_it_may_be_saved() {
    const COLD: TableDefinition<&str, &[u8]> = TableDefinition::new("cold");
    let rig = Rig::new();
    {
        let db = rig.slot.get(|| rig.path()).expect("open");
        let txn = db.begin_write().expect("begin");
        {
            // Two rows of their own pages: redb reads a table's root page
            // when the table is opened, so "k" must not be on it.
            let mut t = txn.open_table(COLD).expect("table");
            for key in ["a", "k"] {
                t.insert(key, [1u8; 100_000].as_slice()).expect("insert");
            }
        }
        txn.commit().expect("commit");
    }
    // A new handle has nothing of that table in memory.
    assert!(rig.slot.release(Duration::from_secs(5)));
    let slot = StoreSlot::new(Duration::from_millis(50), Duration::from_millis(200));
    let disk = slot.test_disk();
    let db = slot.get(|| rig.path()).expect("open again");
    let cold = db.begin_read().expect("read").open_table(COLD).expect("table");
    let txn = db.begin_write().expect("begin");
    {
        let mut t = txn.open_table(TABLE).expect("table");
        t.insert("unsure", [2u8; 100].as_slice()).expect("insert");
    }
    let dying = disk.clone();
    *disk.on_header.lock().expect("hook") = Some(Box::new(move || {
        dying.set(DiskMode::Dead);
        let failed = std::thread::spawn(move || cold.get("k").is_err()).join().expect("reader");
        assert!(failed, "the read went to the disk");
    }));
    let e = txn.commit().expect_err("the disk is gone").to_string();
    assert!(e.contains("may or may not have been saved"), "{e}");
    assert!(!e.contains("Nothing was saved"), "{e}");
}

/// A hand-off while an open is finishing: `release` says the file is
/// closed only once it is, however long the close takes, so the successor
/// opens it at once. For the first open and for a reopen.
#[test]
fn release_waits_for_an_open_that_was_finishing() {
    let released_during_open = |rig: &Rig, opening: &dyn Fn()| {
        std::thread::scope(|s| {
            let release = s.spawn(|| rig.slot.release(Duration::from_secs(10)));
            std::thread::sleep(Duration::from_millis(100));
            *rig.disk.close_takes.lock().expect("close") = Duration::from_millis(400);
            opening();
            assert!(release.join().expect("release"), "released in time");
        });
        assert_eq!(rig.disk.open_files.load(Ordering::Acquire), 0, "closed when release says so");
        drop(Database::open(rig.path()).expect("the successor opens it at once"));
    };

    let rig = Rig::unopened();
    rig.disk.hold.store(true, Ordering::Release);
    std::thread::scope(|s| {
        let first = s.spawn(|| rig.keys());
        rig.until("the first open is done but not back", || rig.disk.held.load(Ordering::Acquire));
        released_during_open(&rig, &|| rig.disk.hold.store(false, Ordering::Release));
        assert_eq!(first.join().expect("caller").expect_err("handed off"), RELEASED);
    });

    let rig = Rig::new();
    rig.disk.hold.store(true, Ordering::Release);
    rig.disk.set(DiskMode::SyncFails);
    rig.write("lost", 100).expect_err("its sync failed");
    rig.disk.set(DiskMode::Works);
    rig.until("the reopen is done but not back", || rig.disk.held.load(Ordering::Acquire));
    released_during_open(&rig, &|| rig.disk.hold.store(false, Ordering::Release));
}

/// Many threads post and read while the disk is full and after: none
/// hangs, none panics, one reopen at a time on one open file, and the
/// store ends up with exactly the lines that were answered as stored.
#[test]
fn concurrent_posts_during_the_error_are_told_the_truth() {
    let rig = Rig::new();
    let stop = AtomicBool::new(false);
    let refused = AtomicUsize::new(0);
    let slowest = std::sync::Mutex::new(Duration::ZERO);
    let timed = |f: &dyn Fn() -> bool| {
        let at = Instant::now();
        let ok = f();
        let mut s = slowest.lock().expect("slowest");
        *s = (*s).max(at.elapsed());
        ok
    };
    let mut stored: Vec<String> = std::thread::scope(|s| {
        let writers: Vec<_> = (0..6)
            .map(|w| {
                let (rig, stop, refused, timed) = (&rig, &stop, &refused, &timed);
                s.spawn(move || {
                    let mut mine = Vec::new();
                    let mut n = 0;
                    while !stop.load(Ordering::Acquire) {
                        let key = format!("w{w}-{n:06}");
                        n += 1;
                        if timed(&|| rig.write(&key, 20_000).is_ok()) {
                            mine.push(key);
                        } else {
                            refused.fetch_add(1, Ordering::AcqRel);
                            std::thread::sleep(Duration::from_millis(2));
                        }
                    }
                    mine
                })
            })
            .collect();
        for _ in 0..2 {
            let (rig, stop, timed) = (&rig, &stop, &timed);
            s.spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    timed(&|| rig.keys().is_ok());
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
        }
        for mode in [DiskMode::Full, DiskMode::SyncFails, DiskMode::Dead] {
            std::thread::sleep(Duration::from_millis(100));
            let before = refused.load(Ordering::Acquire);
            rig.disk.set(mode);
            rig.until("refusals", || refused.load(Ordering::Acquire) > before + 20);
            rig.disk.set(DiskMode::Works);
            rig.until("healed", || rig.slot.trouble().is_none());
        }
        std::thread::sleep(Duration::from_millis(100));
        stop.store(true, Ordering::Release);
        writers.into_iter().flat_map(|w| w.join().expect("no writer panicked")).collect()
    });
    let slowest = *slowest.lock().expect("slowest");
    assert!(slowest < Duration::from_secs(5), "a call took {slowest:?}");
    stored.push("first".into());
    stored.sort();
    let there = rig.keys().expect("reads");
    // A `Dead` disk can't undo a write, and its answer says so: those lines
    // may be there. Nothing answered as stored may be missing.
    let missing: Vec<_> = stored.iter().filter(|k| !there.contains(k)).collect();
    assert!(missing.is_empty(), "answered as stored, not there: {missing:?}");
    let extra = there.len() - stored.len();
    assert!(extra <= 1, "{extra} lines are there that were refused");
    assert_eq!(rig.disk.most_open_files.load(Ordering::Acquire), 1, "never two open handles on the file");
}

/// While the file can't be opened again, calls are refused at once, however
/// many there are, and the tries keep their distance.
#[test]
fn calls_are_refused_at_once_while_the_reopen_waits() {
    let rig = Rig::new();
    rig.disk.set(DiskMode::Dead);
    rig.write("lost", 100).expect_err("the disk is gone");
    let opens = rig.opens();
    let at = Instant::now();
    for _ in 0..1_000 {
        let e = rig.keys().expect_err("refused");
        assert!(e.starts_with("Threads are paused after a disk error"), "{e}");
        assert!(!e.contains(&rig.dir.display().to_string()), "no path in an answer guests may read: {e}");
    }
    assert!(at.elapsed() < Duration::from_secs(2), "1000 refusals took {:?}", at.elapsed());
    std::thread::sleep(Duration::from_millis(800).saturating_sub(at.elapsed()));
    let tries = rig.opens() - opens;
    assert!((1..=8).contains(&tries), "{tries} tries in 0.8 s or so");
    rig.disk.set(DiskMode::Works);
    rig.until("healed", || rig.slot.trouble().is_none());
    assert_eq!(rig.keys().expect("reads"), ["first"]);
}

/// The reopen waits for a reader that still holds the old handle, and the
/// others are refused, not held up behind it.
#[test]
fn the_reopen_waits_for_the_last_holder_of_the_old_handle() {
    let rig = Rig::new();
    let holder = rig.slot.get(|| rig.path()).expect("open");
    let read = holder.begin_read().expect("a read that is running");
    rig.disk.set(DiskMode::SyncFails);
    rig.write("refused", 100).expect_err("its sync failed");
    rig.disk.set(DiskMode::Works);
    let opens = rig.opens();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.opens(), opens, "the old handle is still open");
    rig.keys().expect_err("refused, not waiting");
    drop(read);
    drop(holder);
    rig.until("healed", || rig.slot.trouble().is_none());
    assert_eq!(rig.disk.most_open_files.load(Ordering::Acquire), 1);
}

/// What a reopen must never do to a file it can't read: replace it.
fn damaged(change: impl FnOnce(&std::path::Path)) {
    let rig = Rig::new();
    rig.write("kept", 100_000).expect("healthy");
    rig.disk.set(DiskMode::Dead);
    rig.write("lost", 100).expect_err("the disk is gone");
    rig.until("the old handle is closed", || rig.disk.open_files.load(Ordering::Acquire) == 0);
    change(&rig.path());
    let damaged = std::fs::read(rig.path()).expect("the damaged file");
    rig.disk.set(DiskMode::Works);
    rig.until("damaged", || rig.slot.trouble().is_some_and(|t| t.state() == "damaged"));
    let opens = rig.opens();
    std::thread::sleep(Duration::from_millis(400));
    for e in [rig.write("x", 10).expect_err("refused"), rig.keys().expect_err("refused")] {
        assert!(e.contains("Thread store can't be read"), "{e}");
        assert!(e.contains("kept as it is and no new one was made"), "{e}");
    }
    assert_eq!(rig.opens(), opens, "no more tries on a damaged file");
    let after = std::fs::read(rig.path()).expect("the file is still there");
    assert_eq!(after.len(), damaged.len(), "the file was not replaced");
    // redb may note the recovery it tried in its own header, nothing else.
    assert!(after.iter().skip(4096).eq(damaged.iter().skip(4096)), "the file's contents were not touched");
}

#[test]
fn a_file_that_is_not_a_store_is_kept() {
    damaged(|p| {
        let mut b = std::fs::read(p).expect("read");
        b[..64].fill(b'#');
        std::fs::write(p, b).expect("write");
    });
}

#[test]
fn a_file_cut_short_is_kept() {
    damaged(|p| {
        let f = std::fs::OpenOptions::new().write(true).open(p).expect("open");
        f.set_len(f.metadata().expect("len").len() / 2).expect("cut");
    });
}

#[test]
fn a_file_whose_pages_are_damaged_is_kept() {
    damaged(|p| {
        let mut b = std::fs::read(p).expect("read");
        b[4096..].fill(0xA5);
        std::fs::write(p, b).expect("write");
    });
}

#[test]
fn an_emptied_file_is_not_made_new() {
    damaged(|p| drop(std::fs::File::create(p).expect("empty it")));
}

/// A missing file is not made new either. It may be a disk that comes back,
/// so the tries go on.
#[test]
fn a_missing_file_is_not_made_new_and_heals_when_it_is_back() {
    let rig = Rig::new();
    rig.disk.set(DiskMode::Dead);
    rig.write("lost", 100).expect_err("the disk is gone");
    rig.until("the old handle is closed", || rig.disk.open_files.load(Ordering::Acquire) == 0);
    let away = rig.dir.join("away");
    std::fs::rename(rig.path(), &away).expect("move it away");
    rig.disk.set(DiskMode::Works);
    std::thread::sleep(Duration::from_millis(400));
    assert!(!rig.path().exists(), "no new file");
    rig.keys().expect_err("refused");
    std::fs::rename(&away, rig.path()).expect("back");
    rig.until("healed", || rig.slot.trouble().is_none());
    assert_eq!(rig.keys().expect("reads"), ["first"]);
}

/// The file is swapped for another while the reopen has the first one open
/// already: the store goes on with the one at its path, and nothing is
/// written to the one that was moved away.
#[cfg(unix)]
#[test]
fn a_file_swapped_during_the_reopen_is_not_written_to() {
    let rig = Rig::new();
    let copy = rig.dir.join("copy");
    {
        let other = Rig::new();
        other.write("from the copy", 100).expect("healthy");
        assert!(other.slot.release(Duration::from_secs(5)));
        std::fs::copy(other.path(), &copy).expect("a good copy");
    }
    rig.disk.hold.store(true, Ordering::Release);
    rig.disk.set(DiskMode::SyncFails);
    rig.write("lost", 100).expect_err("its sync failed");
    rig.disk.set(DiskMode::Works);
    rig.until("the reopen is done but not back", || rig.disk.held.load(Ordering::Acquire));
    let away = rig.dir.join("away");
    std::fs::rename(rig.path(), &away).expect("move it away");
    std::fs::rename(&copy, rig.path()).expect("put the copy there");
    rig.disk.hold.store(false, Ordering::Release);
    rig.until("healed", || rig.slot.trouble().is_none());
    rig.write("after", 100).expect("writes");
    assert_eq!(rig.keys().expect("reads"), ["after", "first", "from the copy"]);
    assert!(rig.slot.release(Duration::from_secs(5)));
    let moved = Database::open(&away).expect("the moved file opens");
    let t = moved.begin_read().expect("read").open_table(TABLE).expect("table");
    assert!(t.get("after").expect("get").is_none(), "nothing went to the moved file");
    assert!(t.get("first").expect("get").is_some());
}

/// A hand-off during the trouble: the keeper stops, and the file is free.
#[test]
fn a_release_while_reopening_frees_the_file_for_good() {
    let rig = Rig::new();
    rig.disk.set(DiskMode::Dead);
    rig.write("lost", 100).expect_err("the disk is gone");
    assert!(rig.slot.release(Duration::from_secs(5)), "released");
    rig.disk.set(DiskMode::Works);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(rig.disk.open_files.load(Ordering::Acquire), 0, "the keeper never opens it again");
    assert_eq!(rig.keys().expect_err("refused"), RELEASED);
    assert_eq!(rig.slot.trouble(), None);
    Database::open(rig.path()).expect("the successor opens it");
}

/// A healthy disk: one open for the whole run, no keeper, no extra row.
#[test]
fn a_healthy_run_opens_the_file_once_and_adds_nothing() {
    let rig = Rig::new();
    std::thread::scope(|s| {
        for w in 0..4 {
            let rig = &rig;
            s.spawn(move || {
                for n in 0..50 {
                    rig.write(&format!("w{w}-{n}"), 1_000).expect("write");
                    rig.keys().expect("read");
                }
            });
        }
    });
    assert_eq!(rig.keys().expect("reads").len(), 201);
    assert_eq!(rig.opens(), 1);
    assert_eq!(rig.slot.trouble(), None);
    let db = rig.slot.get(|| rig.path()).expect("open");
    let txn = db.begin_read().expect("read");
    let tables: Vec<String> =
        txn.list_tables().expect("tables").map(|t| redb::TableHandle::name(&t).to_string()).collect();
    assert_eq!(tables, ["lines"]);
}

/// The public calls: a refused post is an error and is on no Thread, a card
/// and its expiry are stored together or not at all.
#[test]
fn a_refused_card_is_on_no_thread_and_never_expires() {
    let store = scoped_for_test();
    let conv = uuid::Uuid::new_v4().to_string();
    let card = |id: &str| OverlayDoc::choice(id.into(), "agent".into(), "owner".into(), "Go?".into(), vec!["Yes".into()], false);
    let extras = CommitExtras { card_expires_at: Some(1_000), ..Default::default() };
    commit_write_with(&card("kept"), Some((&conv, 1)), &[], None, extras).expect("healthy");
    store.disk(DiskMode::SyncFails);
    commit_write_with(&card("refused"), Some((&conv, 2)), &[], None, extras).expect_err("refused");
    store.disk(DiskMode::Works);
    let at = Instant::now();
    while trouble().is_some() {
        assert!(at.elapsed() < Duration::from_secs(20), "never healed: {:?}", trouble());
        std::thread::sleep(Duration::from_millis(10));
    }
    let on: Vec<_> = read_thread(&conv, 0).expect("reads").into_iter().map(|i| i.id).collect();
    assert_eq!(on, ["kept"]);
    let due: Vec<_> = due_card_expiries(2_000).expect("reads").into_iter().map(|(_, card, _)| card).collect();
    assert_eq!(due, ["kept"]);
    assert_eq!(pending_cards(Some(&conv)).expect("reads").len(), 1);
}
