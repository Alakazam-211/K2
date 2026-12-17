//! A real write error from the kernel under the Thread store, and the way
//! back without a restart.
//!
//! The store's file meets a file size limit (`RLIMIT_FSIZE`, which needs no
//! root), so a post fails with the system's own error. The limit is then
//! lifted in the same process: posts work again, every line that was
//! answered as posted is there, and none that was refused is. The limit is
//! process-wide, so it runs in a child process of its own.
#![cfg(unix)]

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use k2_core::overlay::{store, OverlayDoc};

const CHILD_STORE: &str = "K2_TEST_DISK_FULL_STORE";
const CONV: &str = "disk-full";

fn post(seq: i64, bytes: usize) -> Result<String, String> {
    let id = uuid::Uuid::new_v4().to_string();
    let doc = OverlayDoc::text(id.clone(), "owner".into(), "agent".into(), "word ".repeat(bytes / 5), "thread");
    store::commit_write(&doc, Some((CONV, seq)), &[], None).map(|()| id)
}

fn stored() -> Result<BTreeSet<String>, String> {
    Ok(store::read_thread(CONV, 0)?.into_iter().map(|i| i.id).collect())
}

/// No call may hang: each answers within two seconds.
fn answered<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let at = Instant::now();
    let out = f();
    assert!(at.elapsed() < Duration::from_secs(2), "{what} took {:?}", at.elapsed());
    out
}

fn file_limit(soft: libc::rlim_t) {
    let mut l = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_FSIZE, &mut l) }, 0, "getrlimit");
    l.rlim_cur = soft.min(l.rlim_max);
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_FSIZE, &l) }, 0, "setrlimit");
}

/// Not a test: the child process of
/// [`a_write_error_heals_without_a_restart_and_loses_nothing`].
#[test]
#[ignore = "child process of the disk-full test; run by that test"]
fn disk_full_child() {
    let Ok(path) = std::env::var(CHILD_STORE) else {
        // Run by hand with --ignored: nothing to do.
        return;
    };
    // The limit answers with an error, not a signal.
    unsafe { libc::signal(libc::SIGXFSZ, libc::SIG_IGN) };
    let mut posted = BTreeSet::new();
    let mut refused = 0;
    let mut seq = 1;
    posted.insert(post(seq, 100).expect("a healthy store takes a line"));

    file_limit(std::fs::metadata(&path).expect("the store's file").len() as libc::rlim_t);
    let first = loop {
        seq += 1;
        assert!(seq < 2_000, "the store never met its limit");
        match answered("a post", || post(seq, 200_000)) {
            Ok(id) => assert!(posted.insert(id)),
            Err(e) => break e,
        }
    };
    eprintln!("first refusal at line {seq}: {first}");
    assert!(first.contains("File too large"), "the first error is the system's: {first}");
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        seq += 1;
        match answered("a post at the limit", || post(seq, 200_000)) {
            Ok(id) => assert!(posted.insert(id)),
            Err(_) => refused += 1,
        }
        if let Ok(now) = answered("a read at the limit", stored) {
            assert_eq!(now, posted, "exactly the lines answered as posted");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(refused > 0, "the limit holds");

    file_limit(libc::RLIM_INFINITY);
    let lifted = Instant::now();
    loop {
        seq += 1;
        match answered("a post after the limit", || post(seq, 200_000)) {
            Ok(id) => {
                assert!(posted.insert(id));
                break;
            }
            Err(e) if lifted.elapsed() > Duration::from_secs(20) => {
                panic!("still refused {:?} after the limit was lifted: {e}", lifted.elapsed())
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    eprintln!("posts work again {:?} after the limit was lifted", lifted.elapsed());
    assert_eq!(stored().expect("the store reads"), posted, "exactly the lines answered as posted");
}

#[test]
fn a_write_error_heals_without_a_restart_and_loses_nothing() {
    let dir = std::env::temp_dir().join(format!("k2-threads-full-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("k2-threads.redb");
    let out = std::process::Command::new(std::env::current_exe().expect("test exe"))
        .args(["--exact", "disk_full_child", "--ignored", "--nocapture", "--test-threads=1"])
        .env(CHILD_STORE, &path)
        .env("K2_THREADS_REDB", &path)
        .env("HOME", &dir)
        .output()
        .expect("run the child");
    let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 passed"), "the child ran its one test: {said}");
    println!("{said}");
    let _ = std::fs::remove_dir_all(&dir);
}
