//! The open's temp-blob sweep (B-1, Steward's checks): another open never
//! removes a live write, only stale regular files directly in a shard folder
//! go, and a blob write that fails ends the run recorded as failed.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use serde_json::json;

use super::{Behaviour, Fake, Rig};
use crate::compliance::runner::{EngineError, RunRequest, RunScope};
use crate::compliance::store::{Store, BLOB_WRITE_HOOK, TMP_SWEEP_AGE};
use crate::compliance::RunState;

/// The hook is one per process: tests that set it take turns.
static HOOK_TURN: Mutex<()> = Mutex::new(());

/// Runs `f` between each blob's temp write and its rename, for blob folders
/// under `root`, until dropped.
struct BlobHook {
    root: PathBuf,
    _turn: MutexGuard<'static, ()>,
}

impl BlobHook {
    fn set(root: &Path, f: impl Fn(&Path) + Send + 'static) -> Self {
        let turn = HOOK_TURN.lock().unwrap_or_else(|e| e.into_inner());
        *BLOB_WRITE_HOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some((root.to_path_buf(), Box::new(f)));
        Self { root: root.to_path_buf(), _turn: turn }
    }
}

impl Drop for BlobHook {
    fn drop(&mut self) {
        let mut g = BLOB_WRITE_HOOK.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|(r, _)| *r == self.root) {
            *g = None;
        }
    }
}

fn temp_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.starts_with(".tmp-")).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn two_hours_ago() -> SystemTime {
    SystemTime::now() - TMP_SWEEP_AGE - Duration::from_secs(3600)
}

/// A regular file at `p`, last written two hours ago.
fn old_file(p: &Path) {
    std::fs::write(p, b"left by a crash").expect("write");
    std::fs::File::options().write(true).open(p).expect("open").set_modified(two_hours_ago()).expect("mtime");
}

/// Set `p`'s own times (a symlink's or a folder's, never followed) to two
/// hours ago.
#[cfg(unix)]
fn age_nofollow(p: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let secs = two_hours_ago().duration_since(SystemTime::UNIX_EPOCH).expect("epoch").as_secs() as libc::time_t;
    let ts = [libc::timespec { tv_sec: secs, tv_nsec: 0 }, libc::timespec { tv_sec: secs, tv_nsec: 0 }];
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).expect("path");
    // SAFETY: a NUL-ended path and two timespecs.
    let rc = unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
    assert_eq!(rc, 0, "utimensat {}", p.display());
}

/// The overlap: an open (a card read, a CLI-side open) while a run's blob is
/// mid-write leaves that live temp file alone, and the run lands. Bite
/// `oldsweep` (the sweep removes every temp file) fails it.
#[test]
fn an_open_during_a_blob_write_leaves_the_live_temp_file_and_the_run_lands() {
    let rig = Rig::new(true);
    let engine = rig.engine(vec![Fake::new("test.ok", Behaviour::Ok(json!({"n": 1}))).arc()]);
    let fired = Arc::new(AtomicBool::new(false));
    let kept = Arc::new(AtomicBool::new(false));
    let hook = {
        let (root, fired, kept) = (rig.root.clone(), Arc::clone(&fired), Arc::clone(&kept));
        BlobHook::set(&rig.root, move |dir| {
            let before = temp_names(dir);
            let opened = Store::open(&root).map(drop).is_ok();
            kept.store(before.len() == 1 && temp_names(dir) == before, Ordering::SeqCst);
            fired.store(opened, Ordering::SeqCst);
        })
    };
    let out = engine.run_now(RunRequest::manual("daemon", RunScope::All));
    drop(hook);
    assert!(fired.load(Ordering::SeqCst), "an open ran mid-write");
    let out = out.expect("the run lands");
    assert!(kept.load(Ordering::SeqCst), "the open left the run's live temp file");
    assert_eq!(out.state, RunState::Ok);
    let store = engine.existing_store().expect("q").expect("store");
    assert_eq!(store.run(&out.run_id).expect("q").expect("run row").state, RunState::Ok);
    let ev = store.run_evidence(&out.run_id).expect("evidence");
    let hash = ev[0].raw_sha256.clone().expect("a blob");
    assert!(store.read_blob(&hash).expect("read").is_some(), "the blob landed");
}

/// A temp file older than an hour is a crash's leftover and goes; a young
/// one (maybe another process's live write) stays.
#[test]
fn an_old_leftover_temp_file_is_swept_and_a_young_one_stays() {
    let rig = Rig::new(true);
    drop(Store::open(&rig.root).expect("open"));
    let shard = rig.root.join("blobs").join("sha256").join("ab");
    std::fs::create_dir_all(&shard).expect("shard");
    old_file(&shard.join(".tmp-old"));
    std::fs::write(shard.join(".tmp-young"), b"being written").expect("young");
    drop(Store::open(&rig.root).expect("reopen"));
    assert_eq!(temp_names(&shard), vec![".tmp-young".to_string()]);
}

/// A symlink named `.tmp-*`, a folder named `.tmp-*` (with an old temp file
/// inside) and a symlinked shard are never followed or removed, however old.
#[cfg(unix)]
#[test]
fn the_sweep_never_follows_a_symlink_or_removes_a_folder() {
    let rig = Rig::new(true);
    drop(Store::open(&rig.root).expect("open"));
    let blobs = rig.root.join("blobs").join("sha256");
    let shard = blobs.join("ab");
    std::fs::create_dir_all(&shard).expect("shard");
    let outside = rig.root.parent().expect("parent").join("outside");
    std::fs::create_dir_all(&outside).expect("outside");
    let target = outside.join("target");
    old_file(&target);
    // A symlink named like a temp file, to a file outside.
    let link = shard.join(".tmp-link");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    age_nofollow(&link);
    // A folder named like a temp file, with an old temp file inside.
    let folder = shard.join(".tmp-folder");
    std::fs::create_dir_all(&folder).expect("folder");
    old_file(&folder.join(".tmp-inner"));
    age_nofollow(&folder);
    // A shard that is a symlink to a folder outside with an old temp file.
    old_file(&outside.join(".tmp-out"));
    std::os::unix::fs::symlink(&outside, blobs.join("cd")).expect("shard symlink");

    drop(Store::open(&rig.root).expect("reopen"));
    assert!(std::fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()), "the symlink stays");
    assert!(target.is_file(), "its target stays");
    assert!(folder.is_dir(), "the folder stays");
    assert!(folder.join(".tmp-inner").is_file(), "nothing inside it is touched");
    assert!(outside.join(".tmp-out").is_file(), "a symlinked shard is never followed");
}

/// A run whose blob write fails (here its temp file goes before the rename,
/// as the old sweep in another process did) ends recorded as failed with its
/// error: the card's last run says failed, never a missing or running row.
#[test]
fn a_failed_blob_write_ends_the_run_recorded_as_failed() {
    let rig = Rig::new(true);
    let engine = rig.engine(vec![Fake::new("test.ok", Behaviour::Ok(json!({"n": 1}))).arc()]);
    let hook = BlobHook::set(&rig.root, |dir| {
        for n in temp_names(dir) {
            std::fs::remove_file(dir.join(n)).expect("remove the temp file");
        }
    });
    let res = engine.run_now(RunRequest::manual("daemon", RunScope::All));
    drop(hook);
    assert!(matches!(res, Err(EngineError::Store(_))), "the run reports the store error");
    let store = engine.existing_store().expect("q").expect("store");
    let runs = store.runs(10).expect("runs");
    assert_eq!(runs.len(), 1, "{runs:?}");
    let run = &runs[0];
    assert_eq!(run.state, RunState::Failed);
    assert!(run.finished_at.is_some(), "finished, not left running");
    assert_eq!((run.collectors_ok, run.collectors_failed), (0, 1));
    let note: serde_json::Value = serde_json::from_str(run.note.as_deref().expect("a note")).expect("json");
    let err = note["error"].as_str().expect("the error");
    assert!(err.starts_with("compliance store: "), "{err}");
    assert_eq!(store.last_full_run().expect("q").expect("the last run").run_id, run.run_id, "the card's last run");
}

/// The sweep lists a shard through the folder it opened, never by its path
/// again: a folder swapped into the shard's place between the open and the
/// listing is never listed, and the folder that was opened is still swept:
/// its stale temp file goes, wherever it moved (a listing by path would
/// never see it).
/// Bite `pathlist` (list by path) fails it.
#[cfg(unix)]
#[test]
fn the_sweep_lists_the_shard_it_opened_not_a_folder_swapped_in() {
    use crate::compliance::store::SWEEP_OPEN_HOOK;
    let rig = Rig::new(true);
    drop(Store::open(&rig.root).expect("create"));
    let shard = rig.root.join("blobs").join("sha256").join("ab");
    std::fs::create_dir_all(&shard).expect("shard");
    old_file(&shard.join(".tmp-opened-0001"));
    let moved = rig.root.join("blobs").join("sha256").join("moved-away");
    let swapped = Arc::new(AtomicBool::new(false));
    {
        let (shard, moved, swapped) = (shard.clone(), moved.clone(), Arc::clone(&swapped));
        *SWEEP_OPEN_HOOK.lock().unwrap_or_else(|e| e.into_inner()) = Some((
            rig.root.clone(),
            Box::new(move |p: &Path| {
                if p == shard && !swapped.swap(true, Ordering::SeqCst) {
                    std::fs::rename(&shard, &moved).expect("move the opened folder away");
                    std::fs::create_dir(&shard).expect("a folder swapped in");
                    std::fs::write(shard.join(".tmp-swapped-in-0001"), b"fresh").expect("a fresh temp file");
                }
            }),
        ));
    }
    let opened = Store::open(&rig.root).map(drop);
    {
        let mut g = SWEEP_OPEN_HOOK.lock().unwrap_or_else(|e| e.into_inner());
        if g.as_ref().is_some_and(|(r, _)| *r == rig.root) {
            *g = None;
        }
    }
    opened.expect("open");
    assert!(swapped.load(Ordering::SeqCst), "the swap ran between the open and the listing");
    assert!(shard.join(".tmp-swapped-in-0001").is_file(), "the swapped-in folder is left alone");
    assert!(!moved.join(".tmp-opened-0001").exists(), "the opened folder is swept through its descriptor");
}

/// A run whose final run-row write fails (and the write of its failure
/// too) is left `running`. It never stays the current run: the next run of
/// the same daemon marks it failed before its own row (bite `stuckrun`),
/// and after a restart the first read marks it failed before the card shows
/// it, with no run needed (bite `stuckread`).
#[test]
fn a_run_left_running_by_a_failed_final_write_is_failed_at_the_next_start() {
    use crate::compliance::store::FINISH_RUN_FAILS;
    struct Fails(PathBuf);
    impl Drop for Fails {
        fn drop(&mut self) {
            let mut g = FINISH_RUN_FAILS.lock().unwrap_or_else(|e| e.into_inner());
            if g.as_ref() == Some(&self.0) {
                *g = None;
            }
        }
    }
    let stuck_run = |rig: &Rig, engine: &Arc<crate::compliance::Engine>| -> String {
        *FINISH_RUN_FAILS.lock().unwrap_or_else(|e| e.into_inner()) = Some(rig.root.clone());
        let fails = Fails(rig.root.clone());
        let res = engine.run_now(RunRequest::manual("daemon", RunScope::All));
        drop(fails);
        assert!(matches!(res, Err(EngineError::Store(_))), "the run reports the failed write");
        let raw = Store::open_existing(&rig.root).expect("q").expect("store");
        let runs = raw.runs(10).expect("runs");
        assert_eq!(runs[0].state, RunState::Running, "the row is left running: {runs:?}");
        runs[0].run_id.clone()
    };
    let collectors = || vec![Fake::new("test.ok", Behaviour::Ok(json!({"n": 1}))).arc()];

    // The same daemon's next run.
    let rig = Rig::new(true);
    let engine = rig.engine(collectors());
    let id = stuck_run(&rig, &engine);
    rig.clock.fetch_add(60_000, Ordering::SeqCst);
    let next = engine.run_now(RunRequest::manual("daemon", RunScope::All)).expect("the next run");
    let store = engine.existing_store().expect("q").expect("store");
    let old = store.run(&id).expect("q").expect("row");
    assert_eq!(old.state, RunState::Failed, "marked failed at the next run");
    assert!(old.finished_at.is_some());
    assert_eq!(store.run(&next.run_id).expect("q").expect("row").state, RunState::Ok);
    let runs = store.runs(10).expect("runs");
    assert_eq!(runs[0].run_id, next.run_id, "the newest run is the new one");
    assert!(runs.iter().all(|r| r.state != RunState::Running), "no run left running: {runs:?}");

    // A restart: the first read marks it, before any run.
    let rig = Rig::new(true);
    let engine = rig.engine(collectors());
    let id = stuck_run(&rig, &engine);
    rig.clock.fetch_add(60_000, Ordering::SeqCst);
    let restarted = rig.engine(collectors());
    let store = restarted.existing_store().expect("q").expect("store");
    let old = store.run(&id).expect("q").expect("row");
    assert_eq!(old.state, RunState::Failed, "marked failed at the first read after a restart");
    assert!(old.finished_at.is_some());
}

/// S4 (Steward, 0.46.20): the first read after a start fails only runs that
/// started before this engine existed. A run of this process still going
/// when that read lands is left alone, never failed. Bite `racefail` (the
/// first sweep fails every running row) fails it.
#[test]
fn the_first_read_after_a_start_never_fails_a_run_of_this_process() {
    use crate::compliance::store::RunRow;
    use crate::compliance::Trigger;
    let rig = Rig::new(true);
    let row = |id: &str, at: i64| RunRow {
        run_id: id.into(),
        trigger: Trigger::Manual,
        triggered_by: "daemon".into(),
        scope: "all".into(),
        started_at: at,
        finished_at: None,
        state: RunState::Running,
        collectors_ok: 0,
        collectors_failed: 0,
        k2_version: "t".into(),
        server_id: "s".into(),
        note: None,
    };
    let old_at = rig.clock.load(Ordering::SeqCst);
    Store::open(&rig.root).expect("store").insert_run(&row("cr_before", old_at)).expect("an old row left running");
    rig.clock.fetch_add(60_000, Ordering::SeqCst);
    let engine = rig.engine(vec![Fake::new("test.ok", Behaviour::Ok(json!({"n": 1}))).arc()]);
    let live_at = rig.clock.load(Ordering::SeqCst) + 1;
    // A run of this process, its row written, still going.
    Store::open(&rig.root).expect("store").insert_run(&row("cr_live", live_at)).expect("a live row");
    let store = engine.existing_store().expect("q").expect("store");
    assert_eq!(store.run("cr_before").expect("q").expect("row").state, RunState::Failed, "the old row is failed");
    assert_eq!(store.run("cr_live").expect("q").expect("row").state, RunState::Running, "the live run is left alone");
}
