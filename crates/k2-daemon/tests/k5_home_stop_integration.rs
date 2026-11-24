//! The K5 bridge's stop, on the real binary: a daemon started on a home K5
//! owns exits 77 and writes nothing (no lock, no database, no log, no
//! ~/.k2), whichever way the marker says K5 owns it. Throwaway homes only;
//! the environment is cleared, so no supervisor is asked to do anything
//! (no launchd label, and the Linux self-stop only ever stops
//! k2-daemon.service).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("k2-k5stop-{tag}-{}-{}", std::process::id(), Instant::now().elapsed().as_nanos()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    std::fs::canonicalize(&p).unwrap()
}

/// Every entry under `root`: kind, bytes, link target.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            let meta = std::fs::symlink_metadata(&p).unwrap();
            let what = if meta.file_type().is_symlink() {
                format!("link {:?}", std::fs::read_link(&p).unwrap())
            } else if meta.is_dir() {
                todo.push(p.clone());
                "dir".into()
            } else {
                format!("file {:?}", std::fs::read(&p).unwrap())
            };
            out.insert(p, what);
        }
    }
    out
}

/// Start the daemon on `home`; it must end by itself within 30 s.
fn run_daemon(home: &Path) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_k2-daemon"))
        .env_clear()
        .env("PATH", std::env::var("PATH").expect("PATH"))
        .env("HOME", home)
        .env("K2SO_WATCHDOG_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn k2-daemon");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(_status) = child.try_wait().expect("wait") {
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let out = child.wait_with_output().expect("output");
            panic!("the daemon booted on a home K5 owns: {}", String::from_utf8_lossy(&out.stderr));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let out = child.wait_with_output().expect("output");
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn marker(owner: &str, by: &str) -> String {
    format!(r#"{{"marker":"k5-home-takeover","v":1,"owner":{{"binary":{},"kind":"macos-app","id":"dev.k5.app"}},"movedFrom":"/x/.k2","movedAt":1795000000,"byVersion":"{by}"}}"#, serde_json::to_string(owner).unwrap())
}

fn assert_stops_without_writing(home: &Path, why: &str) {
    let before = snapshot(home);
    let (code, stderr) = run_daemon(home);
    assert_eq!(code, Some(77), "{why}: want exit 77; stderr:\n{stderr}");
    assert!(stderr.contains("[k5-marker] this computer runs K5 now"), "{why}: the one line; stderr:\n{stderr}");
    assert_eq!(snapshot(home), before, "{why}: the daemon wrote to the home");
}

#[test]
fn a_home_another_program_owns_stops_the_daemon_with_77_and_no_writes() {
    let home = scratch("other");
    std::fs::create_dir_all(home.join(".k5")).unwrap();
    std::fs::write(home.join(".k5/k2.db"), b"K5's database").unwrap();
    std::os::unix::fs::symlink(".k5", home.join(".k2")).unwrap();
    std::fs::write(home.join(".k5/takeover.json"), marker("/Applications/K5.app/Contents/MacOS/k5-daemon", "0.47.0")).unwrap();
    assert_stops_without_writing(&home, "owned by K5.app");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_home_this_binary_owns_but_a_newer_version_moved_stops_too() {
    let home = scratch("newer");
    std::fs::create_dir_all(home.join(".k5")).unwrap();
    std::os::unix::fs::symlink(".k5", home.join(".k2")).unwrap();
    let me = std::fs::canonicalize(env!("CARGO_BIN_EXE_k2-daemon")).unwrap();
    std::fs::write(home.join(".k5/takeover.json"), marker(&me.to_string_lossy(), "99.0.0")).unwrap();
    assert_stops_without_writing(&home, "a downgrade onto a moved home");
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn a_marked_k5_home_with_no_k2_link_stops_and_no_k2_is_made() {
    let home = scratch("nolink");
    std::fs::create_dir_all(home.join(".k5")).unwrap();
    std::fs::write(home.join(".k5/takeover.json"), marker("/opt/k5/k5-daemon", "0.47.0")).unwrap();
    assert_stops_without_writing(&home, "no ~/.k2 beside a marked ~/.k5");
    assert!(home.join(".k2").symlink_metadata().is_err(), "no ~/.k2 was made");
    std::fs::remove_dir_all(&home).unwrap();
}
