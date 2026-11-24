//! The marker reader over the shared table (`takeover_marker_table.txt`,
//! which the shell CLI's twin reads too), plus what the table can't say:
//! the log lines, the override, a reader that never writes, and the
//! version order.

use super::*;
use std::collections::BTreeMap;

const TABLE: &str = include_str!("takeover_marker_table.txt");
const OWN_VERSION: &str = "0.46.19";

struct Scratch(PathBuf);
impl Scratch {
    fn new(tag: &str) -> Self {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("k2-k5marker-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Scratch(std::fs::canonicalize(&p).unwrap())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One row: name, layout, body, answer.
fn rows() -> Vec<(String, String, String, String)> {
    TABLE
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let parts: Vec<&str> = l.split(" | ").collect();
            assert_eq!(parts.len(), 4, "a table row has four parts: {l}");
            (parts[0].trim().into(), parts[1].trim().into(), parts[2].trim().into(), parts[3].trim().into())
        })
        .collect()
}

/// Build the row's layout under `home`; returns the folder the marker goes in.
fn layout(home: &Path, kind: &str) -> Option<PathBuf> {
    let k2 = home.join(".k2");
    let k5 = home.join(".k5");
    match kind {
        "k2dir" => {
            std::fs::create_dir_all(&k2).unwrap();
            Some(k2)
        }
        "k2->k5" => {
            std::fs::create_dir_all(&k5).unwrap();
            link(".k5", &k2);
            Some(k5)
        }
        "k2->data" => {
            let data = home.join("data");
            std::fs::create_dir_all(&data).unwrap();
            link("data", &k2);
            Some(data)
        }
        "k5only" => {
            std::fs::create_dir_all(&k5).unwrap();
            Some(k5)
        }
        "both" => {
            std::fs::create_dir_all(&k2).unwrap();
            std::fs::create_dir_all(&k5).unwrap();
            Some(k5)
        }
        "none" => None,
        "dangling" => {
            link("nowhere", &k2);
            None
        }
        other => panic!("unknown layout {other}"),
    }
}

#[cfg(unix)]
fn link(target: &str, at: &Path) {
    std::os::unix::fs::symlink(target, at).unwrap();
}
#[cfg(windows)]
fn link(target: &str, at: &Path) {
    let full = at.parent().unwrap().join(target);
    if full.is_dir() || !full.exists() {
        std::os::windows::fs::symlink_dir(target, at).unwrap();
    } else {
        std::os::windows::fs::symlink_file(target, at).unwrap();
    }
}

fn body_bytes(body: &str, me: &Path, other: &Path, gone: &Path) -> Option<Vec<u8>> {
    let json_str = |p: &Path| serde_json::to_string(&p.to_string_lossy()).unwrap();
    let json_str = |p: &Path| json_str(p)[1..json_str(p).len() - 1].to_string();
    Some(match body {
        "@none" => return None,
        "@empty" => Vec::new(),
        "@notjson" => b"marker = k5-home-takeover\n".to_vec(),
        "@bom" => {
            let mut v = vec![0xEF, 0xBB, 0xBF];
            v.extend_from_slice(format!(r#"{{"marker":"k5-home-takeover","v":1,"owner":{{"binary":"{}"}}}}"#, json_str(other)).as_bytes());
            v
        }
        "@big" => {
            let head = format!(r#"{{"marker":"k5-home-takeover","v":1,"owner":{{"binary":"{}"}},"pad":""#, json_str(other));
            let mut s = head;
            while s.len() < 4998 {
                s.push('x');
            }
            s.push_str("\"}");
            assert_eq!(s.len(), 5000);
            s.into_bytes()
        }
        json => json.replace("$SELF", &json_str(me)).replace("$OTHER", &json_str(other)).replace("$GONE", &json_str(gone)).into_bytes(),
    })
}

/// Every file, folder and link under `root`: kind, bytes, link target.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let meta = std::fs::symlink_metadata(&p).unwrap();
            let what = if meta.file_type().is_symlink() {
                format!("link {:?}", std::fs::read_link(&p).unwrap())
            } else if meta.is_dir() {
                todo.push(p.clone());
                "dir".to_string()
            } else {
                format!("file {:?} {:?}", std::fs::read(&p).unwrap(), meta.modified().ok())
            };
            out.insert(p, what);
        }
    }
    out
}

/// Every row of the shared table gives its answer, and reading never
/// changes the home.
#[test]
fn every_row_of_the_shared_table() {
    let rows = rows();
    assert!(rows.len() >= 30, "the table has its rows ({})", rows.len());
    for (name, kind, body, want) in rows {
        let s = Scratch::new("row");
        let bin = s.0.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let me = bin.join("k2-daemon");
        let other = bin.join("k5-daemon");
        std::fs::write(&me, b"me").unwrap();
        std::fs::write(&other, b"other").unwrap();
        let gone = s.0.join("moved-away/K5.app/k5-daemon");
        let home = s.0.join("home");
        std::fs::create_dir_all(&home).unwrap();
        let folder = layout(&home, &kind);
        if let Some(bytes) = body_bytes(&body, &me, &other, &gone) {
            let folder = folder.unwrap_or_else(|| panic!("{name}: a marker needs a folder"));
            std::fs::write(folder.join(MARKER_FILE), bytes).unwrap();
        }
        let before = snapshot(&s.0);
        let got = check(Some(&home), None, Some(&me), OWN_VERSION);
        assert_eq!(snapshot(&s.0), before, "{name}: the reader changed the home");
        let got_word = match &got {
            HomeOwner::Start { .. } => "start",
            HomeOwner::K5 { reason: StopReason::AnotherProgram, .. } => "stop another",
            HomeOwner::K5 { reason: StopReason::NewerVersion, .. } => "stop newer",
        };
        assert_eq!(got_word, want, "{name}: {got:?}");
        assert_eq!(got.stops(), want.starts_with("stop"), "{name}");
    }
}

/// Today's computer (a real `~/.k2`, no `~/.k5`, no marker) and one with
/// no home yet start with nothing to log: the boot is as before.
#[test]
fn todays_computer_starts_with_nothing_to_say() {
    let s = Scratch::new("today");
    let me = s.0.join("k2-daemon");
    std::fs::write(&me, b"me").unwrap();
    assert_eq!(check(Some(&s.0), None, Some(&me), OWN_VERSION), HomeOwner::Start { note: None });
    std::fs::create_dir_all(s.0.join(".k2")).unwrap();
    std::fs::write(s.0.join(".k2/k2.db"), b"db").unwrap();
    let got = check(Some(&s.0), None, Some(&me), OWN_VERSION);
    assert_eq!(got, HomeOwner::Start { note: None });
    assert_eq!(got.log_line(), None);
    assert_eq!(check(None, None, Some(&me), OWN_VERSION), HomeOwner::Start { note: None }, "no user home");
}

/// A K5-shaped home that does not count says why in one line; a counted
/// marker's line names the owner and the version.
#[test]
fn the_log_lines() {
    let s = Scratch::new("lines");
    let me = s.0.join("k2-daemon");
    std::fs::write(&me, b"me").unwrap();
    std::fs::create_dir_all(s.0.join(".k5")).unwrap();
    link(".k5", &s.0.join(".k2"));
    let got = check(Some(&s.0), None, Some(&me), OWN_VERSION);
    let line = got.log_line().expect("a link to .k5 without a marker is logged");
    assert!(line.starts_with("[k5-marker] starting: ") && line.contains("has no takeover.json"), "{line}");

    std::fs::write(s.0.join(".k5").join(MARKER_FILE), b"{").unwrap();
    let line = check(Some(&s.0), None, Some(&me), OWN_VERSION).log_line().unwrap();
    assert!(line.contains("is not a K5 marker: not JSON"), "{line}");

    std::fs::write(
        s.0.join(".k5").join(MARKER_FILE),
        br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/Applications/K5.app/Contents/MacOS/k5-daemon","kind":"macos-app","id":"dev.k5.app"},"byVersion":"0.47.0"}"#,
    )
    .unwrap();
    let got = check(Some(&s.0), None, Some(&me), OWN_VERSION);
    let HomeOwner::K5 { marker, reason } = &got else { panic!("{got:?}") };
    assert_eq!(*reason, StopReason::AnotherProgram);
    assert_eq!(marker.owner_id.as_deref(), Some("dev.k5.app"));
    assert_eq!(marker.owner_kind.as_deref(), Some("macos-app"));
    assert_eq!(marker.v, 1);
    assert_eq!(
        got.log_line().unwrap(),
        "[k5-marker] this computer runs K5 now (the home is owned by another program; owner /Applications/K5.app/Contents/MacOS/k5-daemon (dev.k5.app), written by 0.47.0): starting nothing"
    );
}

/// With the home override set, the marker is read in the override's real
/// folder, whatever is under the user home.
#[test]
fn the_override_is_the_home() {
    let s = Scratch::new("override");
    let me = s.0.join("k2-daemon");
    std::fs::write(&me, b"me").unwrap();
    let rig = s.0.join("rig-home");
    std::fs::create_dir_all(&rig).unwrap();
    let user = s.0.join("user");
    std::fs::create_dir_all(user.join(".k5")).unwrap();
    std::fs::write(user.join(".k5").join(MARKER_FILE), br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/x"}}"#).unwrap();
    assert_eq!(check(Some(&user), Some(&rig), Some(&me), OWN_VERSION), HomeOwner::Start { note: None }, "the user home's .k5 is not read");
    std::fs::write(rig.join(MARKER_FILE), br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/x"}}"#).unwrap();
    assert!(check(Some(&user), Some(&rig), Some(&me), OWN_VERSION).stops());
    assert_eq!(check(Some(&user), Some(&s.0.join("missing")), Some(&me), OWN_VERSION), HomeOwner::Start { note: None });
}

/// This program's path unknown: a counted marker stops (it can't be ours).
#[test]
fn an_unknown_own_path_is_another_program() {
    let s = Scratch::new("noexe");
    std::fs::create_dir_all(s.0.join(".k5")).unwrap();
    std::fs::write(s.0.join(".k5").join(MARKER_FILE), br#"{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/x"}}"#).unwrap();
    let got = check(Some(&s.0), None, None, OWN_VERSION);
    assert!(matches!(got, HomeOwner::K5 { reason: StopReason::AnotherProgram, .. }), "{got:?}");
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
    assert!(!newer_than("0.47.", "0.46.19"));
    assert!(!newer_than("0.47.0.1", "0.46.19"));
    assert!(!newer_than("0.47.0", "unknown"));
}

/// What K5's writer writes, this reader reads: another program stops, the
/// owner itself starts; the file is 0600 and leaves no temporary behind;
/// removing it gives the home back.
#[test]
fn the_writer_and_the_reader_agree() {
    let s = Scratch::new("writer");
    let me = s.0.join("k2-daemon");
    let k5d = s.0.join("k5-daemon");
    std::fs::write(&me, b"me").unwrap();
    std::fs::write(&k5d, b"k5").unwrap();
    std::fs::create_dir_all(s.0.join(".k5")).unwrap();
    link(".k5", &s.0.join(".k2"));
    let rec = MarkerRecord {
        owner_binary: k5d.clone(),
        owner_kind: "manual".into(),
        owner_id: String::new(),
        moved_from: s.0.join(".k2"),
        moved_at: 1_795_000_000,
        by_version: "0.47.0".into(),
    };
    write_marker(&s.0.join(".k5"), &rec).unwrap();
    let got = check(Some(&s.0), None, Some(&me), OWN_VERSION);
    let HomeOwner::K5 { marker, reason: StopReason::AnotherProgram } = &got else { panic!("{got:?}") };
    assert_eq!(marker.owner_id, None, "an empty id is none");
    assert_eq!(marker.by_version.as_deref(), Some("0.47.0"));
    assert_eq!(check(Some(&s.0), None, Some(&k5d), "0.47.0"), HomeOwner::Start { note: Some(format!("{} names this program as the owner (a restart of the owner)", s.0.join(".k5").join(MARKER_FILE).display())) });
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(s.0.join(".k5").join(MARKER_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
    }
    let names: Vec<String> = std::fs::read_dir(s.0.join(".k5")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, vec![MARKER_FILE.to_string()], "no temporary left");
    // A relative program path is refused, and writes nothing new.
    let mut rel = rec.clone();
    rel.owner_binary = PathBuf::from("k5-daemon");
    assert!(write_marker(&s.0.join(".k5"), &rel).is_err());
    remove_marker(&s.0.join(".k5")).unwrap();
    remove_marker(&s.0.join(".k5")).unwrap();
    assert!(!check(Some(&s.0), None, Some(&me), OWN_VERSION).stops(), "the home is given back");
}

/// A reader racing a rewrite sees one whole version, never half a file
/// (Unix: Windows refuses a rename over a file another handle reads).
#[cfg(unix)]
#[test]
fn a_reader_during_a_rewrite_sees_one_whole_version() {
    let s = Scratch::new("race");
    let home = s.0.join(".k5");
    std::fs::create_dir_all(&home).unwrap();
    let rec = |v: &str| MarkerRecord {
        owner_binary: PathBuf::from(if cfg!(windows) { r"C:\K5\k5-daemon.exe" } else { "/opt/k5/k5-daemon" }),
        owner_kind: "manual".into(),
        owner_id: String::new(),
        moved_from: s.0.join(".k2"),
        moved_at: 1,
        by_version: v.into(),
    };
    write_marker(&home, &rec("0.47.0")).unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reader = {
        let (home, stop) = (home.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut reads = 0;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let m = read_marker(&home.join(MARKER_FILE)).expect("always a whole marker").expect("always there");
                assert!(matches!(m.by_version.as_deref(), Some("0.47.0") | Some("0.47.1")), "{m:?}");
                reads += 1;
            }
            reads
        })
    };
    for i in 0..300 {
        write_marker(&home, &rec(if i % 2 == 0 { "0.47.1" } else { "0.47.0" })).unwrap();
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
    assert!(reads_the_marker("0.47.0"));
    assert!(!reads_the_marker("0.46.18"));
    // The file's rule: one x.y.z line, comments allowed.
    assert_eq!(bridge_version_from("# c\n0.46.20\n"), Some("0.46.20"));
    for bad in ["", "# only\n", "0.46\n", "0.46.20\n0.46.21\n", "v0.46.20\n", "0.46.x\n", "0.46.20-rc\n"] {
        assert_eq!(bridge_version_from(bad), None, "{bad:?}");
    }
}

#[test]
fn the_exit_code_is_its_own() {
    assert_eq!(EXIT_K5_OWNS_HOME, 77);
}
