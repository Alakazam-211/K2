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
