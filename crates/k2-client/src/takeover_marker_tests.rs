//! The marker's format, K5's writer, and the careful reader. Whether a
//! marker counts is `k5_bridge::moved`'s question (its tests).

use super::*;

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let d = std::env::temp_dir().join(format!("k2-marker-{tag}-{}", std::process::id())).join(format!("{:?}", std::thread::current().id()).replace(['(', ')'], ""));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rec(home: &Path, v: &str) -> MarkerRecord {
    MarkerRecord {
        owner_binary: PathBuf::from(if cfg!(windows) { r"C:\K5\k5-daemon.exe" } else { "/opt/k5/k5-daemon" }),
        owner_kind: "manual".into(),
        owner_id: String::new(),
        moved_from: home.join(".k2"),
        moved_at: 1_795_000_000,
        by_version: v.into(),
    }
}

#[test]
fn version_order() {
    assert!(newer_than("0.47.0", "0.46.19"));
    assert!(newer_than("0.46.20", "0.46.19"));
    assert!(newer_than("1", "0.46.19"));
    assert!(newer_than("v0.47.0", "0.46.19"));
    assert!(newer_than("0.47.0-rc.1", "0.46.19"));
    assert!(!newer_than("0.46.19", "0.46.19"));
    assert!(!newer_than("0.46.18", "0.46.19"));
    assert!(!newer_than("0.46", "0.46.19"));
    assert!(!newer_than("later", "0.46.19"));
    assert!(!newer_than("0.47.0", "unknown"));
}

/// What K5's writer writes, this reader reads; 0600, no temporary left, a
/// relative program refused; removing it twice is fine.
#[test]
fn the_writer_and_the_reader_agree() {
    let s = Scratch::new("writer");
    let home = s.0.join(".k5");
    std::fs::create_dir_all(&home).unwrap();
    write_marker(&home, &rec(&s.0, "0.47.0")).unwrap();
    let m = read_marker_at(&home.join(MARKER_FILE)).unwrap().expect("a marker");
    assert_eq!(m.by_version.as_deref(), Some("0.47.0"));
    assert_eq!(m.owner_id, None, "an empty id is none");
    assert!(m.owner_binary.ends_with("k5-daemon") || m.owner_binary.ends_with("k5-daemon.exe"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(home.join(MARKER_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let names: Vec<String> = std::fs::read_dir(&home).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec![MARKER_FILE.to_string()], "no temporary left");
    let mut rel = rec(&s.0, "0.47.0");
    rel.owner_binary = PathBuf::from("k5-daemon");
    assert!(write_marker(&home, &rel).is_err());
    remove_marker(&home).unwrap();
    remove_marker(&home).unwrap();
    assert_eq!(read_marker_at(&home.join(MARKER_FILE)).unwrap(), None);
}

/// The reader (Steward L3 S1): one open that never follows a link and never
/// waits on a FIFO; only a regular file of at most 4096 bytes.
#[cfg(unix)]
#[test]
fn the_reader_takes_only_a_small_regular_file() {
    let s = Scratch::new("shapes");
    let good = br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/opt/k5/k5-daemon"}}"#;
    let real = s.0.join("real.json");
    std::fs::write(&real, good).unwrap();
    assert!(read_marker_at(&real).unwrap().is_some());
    // A link to a good marker: refused (never followed).
    let link = s.0.join("link.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(read_marker_at(&link).is_err());
    // A FIFO: refused at once, no hang.
    let fifo = s.0.join("fifo.json");
    let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
    let t = std::time::Instant::now();
    assert!(read_marker_at(&fifo).is_err());
    assert!(t.elapsed() < std::time::Duration::from_secs(2));
    // A folder, a large file, garbage: refused.
    std::fs::create_dir(s.0.join("dir.json")).unwrap();
    assert!(read_marker_at(&s.0.join("dir.json")).is_err());
    std::fs::write(s.0.join("big.json"), vec![b' '; 5000]).unwrap();
    assert!(read_marker_at(&s.0.join("big.json")).is_err());
    std::fs::write(s.0.join("bad.json"), b"{not json").unwrap();
    assert!(read_marker_at(&s.0.join("bad.json")).is_err());
    assert_eq!(read_marker_at(&s.0.join("missing.json")).unwrap(), None);
}

/// A reader racing a rewrite sees one whole version, never half a file.
#[cfg(unix)]
#[test]
fn a_reader_during_a_rewrite_sees_one_whole_version() {
    let s = Scratch::new("race");
    let home = s.0.join(".k5");
    std::fs::create_dir_all(&home).unwrap();
    write_marker(&home, &rec(&s.0, "0.47.0")).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader = {
        let (home, stop) = (home.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut reads = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let m = read_marker_at(&home.join(MARKER_FILE)).expect("always a whole marker").expect("always there");
                assert!(matches!(m.by_version.as_deref(), Some("0.47.0") | Some("0.47.1")), "{m:?}");
                reads += 1;
            }
            reads
        })
    };
    for i in 0..300 {
        write_marker(&home, &rec(&s.0, if i % 2 == 0 { "0.47.1" } else { "0.47.0" })).unwrap();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(reader.join().unwrap() > 0);
}

#[test]
fn the_bridge_version_comes_from_the_one_file() {
    let v = bridge_version();
    assert_eq!(Some(v), bridge_version_from(include_str!("../../../brand/k2-bridge-version.txt")));
    assert!(newer_than(v, "0.46.18"), "the bridge is after 0.46.18: {v}");
    assert!(!newer_than(v, "0.46.99") && newer_than("0.47.0", v), "and a 0.46.x: {v}");
    assert!(reads_the_marker(v));
    assert!(!reads_the_marker("0.46.18"));
    assert_eq!(bridge_version_from("# c\n0.46.20\n"), Some("0.46.20"));
    for bad in ["", "# only\n", "0.46\n", "0.46.20\n0.46.21\n", "v0.46.20\n", "0.46.x\n", "0.46.20-rc\n"] {
        assert_eq!(bridge_version_from(bad), None, "{bad:?}");
    }
}

#[test]
fn the_exit_code_is_its_own() {
    assert_eq!(EXIT_K5_OWNS_HOME, 77);
}

/// K5's commit is written once (the Steward, receiver review): its bytes
/// are the commit id, so a second write with other facts (a resume after a
/// crash before `done`, a daemon updated meanwhile, another moved-at)
/// leaves them as they were, and nothing beside it.
#[test]
fn the_commit_marker_is_written_once_and_never_changes() {
    let s = Scratch::new("once");
    let home = s.0.join(".k5");
    std::fs::create_dir_all(&home).unwrap();
    assert!(write_marker_once(&home, &rec(&s.0, "0.47.0")).unwrap(), "the first write writes");
    let first = std::fs::read(home.join(MARKER_FILE)).unwrap();
    let mut later = rec(&s.0, "0.47.1");
    later.moved_at += 60;
    for _ in 0..3 {
        assert!(!write_marker_once(&home, &later).unwrap(), "a later write keeps the one there");
    }
    assert_eq!(std::fs::read(home.join(MARKER_FILE)).unwrap(), first, "the bytes never change");
    let names: Vec<_> = std::fs::read_dir(&home).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, vec![std::ffi::OsString::from(MARKER_FILE)], "no temporary file left");
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(home.join(MARKER_FILE)).unwrap().permissions()) & 0o777, 0o600);
    // Anything at the name counts (fail closed): it is never replaced.
    remove_marker(&home).unwrap();
    std::fs::write(home.join(MARKER_FILE), b"not json").unwrap();
    assert!(!write_marker_once(&home, &rec(&s.0, "0.47.0")).unwrap());
    assert_eq!(std::fs::read(home.join(MARKER_FILE)).unwrap(), b"not json");
}
