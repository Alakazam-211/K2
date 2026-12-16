//! `DaemonPtySession` on the k2-ptyd backend (PRD prd-k2-ptyd-v1 S2).
//!
//! Needs the `k2-ptyd` binaries: `K2_PTYD_BIN`, else this test builds them
//! (`cargo build -p k2-ptyd --bins` into its own target dir,
//! `k2_core::test_env::built_workspace_bin`). A failed build fails loudly. This binary sets `K2_PTYD=1` and a temp `HOME` for
//! itself only; it never touches the real `~/.k2`.

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};

use k2_core::terminal::daemon_pty::{AlacEvent, DaemonPtyConfig, DaemonPtySession};

static SETUP: Once = Once::new();
static SERIAL: Mutex<()> = Mutex::new(());

fn ptyd_bin() -> PathBuf {
    k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd")
}

fn setup() -> std::sync::MutexGuard<'static, ()> {
    let g = match SERIAL.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    SETUP.call_once(|| {
        // Both before HOME moves below: a build here needs cargo's real homes.
        let bin = ptyd_bin();
        test_agent_bin();
        let home = PathBuf::from(format!("/tmp/k2pb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(k2_core::paths::k2_home_in(&home)).unwrap();
        for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_")).collect::<Vec<_>>() {
            std::env::remove_var(k);
        }
        // This test process is not the daemon's systemd unit. Under a CI
        // runner service (GitHub Actions: INVOCATION_ID set, the runner's
        // unit is KillMode=control-group) `current_killmode()` would read the
        // RUNNER's unit and rightly keep survive sessions in-process
        // (`killmode_control-group`). That gate is unit-tested in
        // terminal::ptyd (select_backend); here it must see "not under
        // systemd", as on a dev machine, so the ptyd backend is what's tested.
        std::env::remove_var("INVOCATION_ID");
        std::env::set_var("HOME", &home);
        std::env::set_var("K2_PTYD", "1");
        std::env::set_var("K2_PTYD_BIN", &bin);
        k2_core::terminal::ptyd::client::set_home_for_tests(&k2_core::paths::k2_home_in(&home));
    });
    g
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap())
}

fn cfg(script: &str) -> DaemonPtyConfig {
    DaemonPtyConfig {
        program: Some("/bin/sh".into()),
        args: vec!["-c".into(), script.into()],
        cwd: Some(home()),
        survive: true,
        ..DaemonPtyConfig::default()
    }
}

fn wait_file(p: &PathBuf, within: Duration) -> String {
    let t = Instant::now();
    loop {
        if let Ok(s) = std::fs::read_to_string(p) {
            if !s.is_empty() {
                std::thread::sleep(Duration::from_millis(100));
                return std::fs::read_to_string(p).unwrap();
            }
        }
        assert!(t.elapsed() < within, "{} never written", p.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// macOS: libproc, not `ps` (setuid, so it can't run under a sandbox).
#[cfg(target_os = "macos")]
fn parent_pid(pid: i32) -> i32 {
    k2_core::mac_proc::bsd_info(pid).expect("bsd info").ppid
}

#[cfg(not(target_os = "macos"))]
fn parent_pid(pid: i32) -> i32 {
    let out = std::process::Command::new("ps").args(["-o", "ppid=", "-p", &pid.to_string()]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().parse().expect("ppid")
}

fn alive(pid: i32) -> bool {
    // SAFETY: probe only.
    unsafe { libc::kill(pid, 0) == 0 }
}

fn wait_child_exit(rx: &mut tokio::sync::broadcast::Receiver<AlacEvent>, within: Duration) -> std::process::ExitStatus {
    let t = Instant::now();
    loop {
        match rx.try_recv() {
            Ok(AlacEvent::ChildExit(st)) => return st,
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => panic!("event channel: {e:?}"),
        }
        assert!(t.elapsed() < within, "no ChildExit within {within:?}");
    }
}

fn cpu_secs() -> f64 {
    // SAFETY: getrusage fills a struct.
    unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut ru);
        ru.ru_utime.tv_sec as f64 + ru.ru_utime.tv_usec as f64 / 1e6 + ru.ru_stime.tv_sec as f64 + ru.ru_stime.tv_usec as f64 / 1e6
    }
}

#[test]
fn survive_session_runs_under_ptyd_and_kill_reaps_through_ptyd() {
    let _g = setup();
    let s = DaemonPtySession::spawn(DaemonPtyConfig { program: Some("cat".into()), args: vec![], ..cfg("") }).expect("spawn");
    assert_eq!(s.backend_name(), "ptyd");
    let pid = s.child_pid().expect("pid");
    let ptyd = k2_core::terminal::ptyd::client::global().ptyd_pid().expect("ptyd pid");
    assert_eq!(parent_pid(pid), ptyd, "the agent's parent is ptyd, not the daemon");
    // SAFETY: getpid.
    assert_ne!(ptyd, unsafe { libc::getpid() });
    assert_eq!(k2_core::terminal::ptyd::status_line(), "on");

    // Input in, Term updated by K2's IO loop.
    s.write(b"hello-ptyd\r".to_vec());
    let t = Instant::now();
    while !s.visible_text_rows().iter().any(|r| r.contains("hello-ptyd")) {
        assert!(t.elapsed() < Duration::from_secs(10), "echo never reached the Term: {:?}", s.visible_text_rows());
        std::thread::sleep(Duration::from_millis(20));
    }

    // P26 twin of kill_terminates_and_reaps_child + kill_is_idempotent:
    // pid gone, no waitpid by us (ptyd is the parent), second kill a no-op.
    s.kill();
    assert!(!alive(pid), "child gone after kill()");
    assert!(!s.is_child_alive());
    // Twin of kill_releases_pty_master_fd_with_arc_retained: with the Arc
    // still held, ptyd has dropped the session (stream closed, exit acked).
    let owner = k2_core::terminal::ptyd::client::global().owner().unwrap();
    match owner.request(k2_ptyd::proto::Request::List).unwrap() {
        k2_ptyd::proto::Reply::Sessions { sessions } => {
            assert!(sessions.iter().all(|x| x.pid != pid), "ptyd still holds the killed session: {sessions:?}")
        }
        other => panic!("{other:?}"),
    }
    let t = Instant::now();
    s.kill();
    assert!(t.elapsed() < Duration::from_millis(50), "second kill is a no-op");
}

#[test]
fn label_and_pin_changes_reach_ptyd_meta_without_secrets() {
    let _g = setup();
    std::env::set_var("K2_TEST_CANARY_SECRET", "canary-9c1e");
    let s = DaemonPtySession::spawn(cfg("sleep 30")).expect("spawn");
    std::env::remove_var("K2_TEST_CANARY_SECRET");
    s.set_label("Renamed".into(), true);
    DaemonPtySession::set_pinned(&s, Some((90, 30)), Some("owner".into()));
    let owner = k2_core::terminal::ptyd::client::global().owner().unwrap();
    let sid = s.session_id.to_string();
    let t = Instant::now();
    let meta = loop {
        let k2_ptyd::proto::Reply::Sessions { sessions } = owner.request(k2_ptyd::proto::Request::List).unwrap() else { panic!() };
        let m = sessions.into_iter().find(|x| x.sid == sid).expect("session listed").meta;
        if m["label"] == "Renamed" && m["pin"]["cols"] == 90 {
            break m;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "meta never updated: {m}");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(meta["label_source"], "Locked");
    assert_eq!(meta["pin"]["set_by"], "owner");
    assert_eq!(meta["session_id"], sid);
    assert!(!meta.to_string().contains("canary-9c1e"), "P72: meta never carries env values");
    s.kill();
}

#[test]
fn exit_status_arrives_as_child_exit() {
    let _g = setup();
    let s = DaemonPtySession::spawn(cfg("sleep 0.5; exit 7")).expect("spawn");
    let mut rx = s.subscribe_events();
    let st = wait_child_exit(&mut rx, Duration::from_secs(10));
    assert_eq!(st.code(), Some(7));
}

#[test]
fn child_env_matches_the_in_process_backend() {
    let _g = setup();
    let mut dumps = Vec::new();
    for survive in [false, true] {
        let out = home().join(format!("env-{survive}"));
        let _ = std::fs::remove_file(&out);
        let s = DaemonPtySession::spawn(DaemonPtyConfig { survive, ..cfg(&format!("env | sort > '{}'; sleep 30", out.display())) }).expect("spawn");
        assert_eq!(s.backend_name(), if survive { "ptyd" } else { "in-process" });
        dumps.push(wait_file(&out, Duration::from_secs(10)));
        s.kill();
    }
    assert_eq!(dumps[0], dumps[1], "P15: the ptyd child sees exactly the in-process child's env");
}

/// 0.46.18 (`k2 terminal spawn --command`): what
/// `command_line::spawn_parts` makes of a command line (the login shell with
/// `-lc <line>`) runs the same on the ptyd path and the in-process path:
/// arguments, a pipe and quotes. One word (a path) is no command line and
/// starts as the program itself on both. Before, the whole string was
/// argv[0]: `ptyd spawn: enoent`.
#[test]
fn a_command_line_runs_through_the_login_shell_on_both_backends() {
    use k2_core::terminal::command_line::spawn_parts;
    let _g = setup();
    for survive in [false, true] {
        let backend = if survive { "ptyd" } else { "in-process" };
        let dir = home().join(format!("cmdline-{survive}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let m = |n: &str| dir.join(n);
        let cases = [
            (format!("touch '{}'; echo made > '{}'", m("x").display(), m("multi").display()), m("multi"), "made\n"),
            (format!("echo piped | tr a-z A-Z > '{}'", m("pipe").display()), m("pipe"), "PIPED\n"),
            (format!("printf '%s|%s' \"a b\" 'c d' > '{}'", m("quotes").display()), m("quotes"), "a b|c d"),
        ];
        for (line, out, want) in &cases {
            let (program, args) = spawn_parts(line).unwrap_or_else(|| panic!("{line:?} is a command line"));
            assert_eq!(args, vec!["-lc".to_string(), line.clone()]);
            let s = DaemonPtySession::spawn(DaemonPtyConfig { program: Some(program.clone()), args, cwd: Some(dir.clone()), survive, ..DaemonPtyConfig::default() })
                .unwrap_or_else(|e| panic!("{backend}: {program} -lc {line:?}: {e}"));
            assert_eq!(s.backend_name(), backend);
            assert_eq!(&wait_file(out, Duration::from_secs(15)), want, "{backend}: {line:?}");
            s.kill();
        }
        // Arguments with no shell syntax at all.
        let (program, args) = spawn_parts("sleep 30").expect("a command line");
        let s = DaemonPtySession::spawn(DaemonPtyConfig { program: Some(program.clone()), args, cwd: Some(dir.clone()), survive, ..DaemonPtyConfig::default() })
            .unwrap_or_else(|e| panic!("{backend}: sleep 30: {e}"));
        assert_eq!(s.backend_name(), backend);
        std::thread::sleep(Duration::from_millis(300));
        assert!(alive(s.child_pid().expect("pid")), "{backend}: `{program} -lc 'sleep 30'` is running");
        s.kill();

        // One word, a path: not wrapped, runs as itself.
        let script = m("one-word.sh");
        k2_core::test_env::write_executable(&script, &format!("#!/bin/sh\necho one > '{}'\n", m("one").display()));
        let script_s = script.to_string_lossy().into_owned();
        assert_eq!(spawn_parts(&script_s), None, "one word starts as given");
        // The temp-HOME belt refuses any program outside the system bin
        // dirs; this script is ours.
        let _allow = k2_core::test_env::EnvVar::set(k2_core::terminal::agent_spawn_guard::ALLOW_REAL_ENV, "1");
        let s = DaemonPtySession::spawn(DaemonPtyConfig { program: Some(script_s.clone()), args: vec![], cwd: Some(dir.clone()), survive, ..DaemonPtyConfig::default() })
            .unwrap_or_else(|e| panic!("{backend}: {script_s}: {e}"));
        assert_eq!(s.backend_name(), backend);
        assert_eq!(wait_file(&m("one"), Duration::from_secs(15)), "one\n", "{backend}");
        s.kill();
    }
}

#[test]
fn terminal_query_replies_reach_the_child_live() {
    let _g = setup();
    let out = home().join("cpr");
    let _ = std::fs::remove_file(&out);
    let s = DaemonPtySession::spawn(cfg(&format!(
        "stty raw -echo; printf 'ab\\033[6n'; dd bs=1 count=6 2>/dev/null > '{}'; sleep 30",
        out.display()
    )))
    .expect("spawn");
    assert_eq!(wait_file(&out, Duration::from_secs(10)), "\x1b[1;3R", "the CPR answer was typed into the child");
    s.kill();
}

#[test]
fn resize_reaches_the_child() {
    let _g = setup();
    let out = home().join("size");
    let _ = std::fs::remove_file(&out);
    let s = DaemonPtySession::spawn(cfg(&format!("sleep 1; stty size > '{}'; sleep 30", out.display()))).expect("spawn");
    s.resize(100, 40);
    assert_eq!(wait_file(&out, Duration::from_secs(10)).trim(), "40 100");
    s.kill();
}

/// S3 (PRD §7.7, §7.9, P34, P75): a new daemon ADOPTS the session a
/// previous daemon left in ptyd. B0 lists it without ending it; `adopt`
/// rebuilds the Term from the ring with the same pid; the terminal query
/// in the replayed bytes is NOT answered (zero bytes reach the child);
/// live input works after the switch; `detach` lets go without ending it.
#[test]
fn a_new_daemon_adopts_a_session_left_by_a_previous_daemon() {
    let _g = setup();
    use k2_ptyd::proto::{Reply, Request};
    let home2 = PathBuf::from(format!("/tmp/k2pb2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home2);
    std::fs::create_dir_all(&home2).unwrap();
    let got = home2.join("stdin-bytes");
    k2_ptyd::launch::spawn_detached(&ptyd_bin(), &home2, &[]).expect("launch ptyd for home2");
    let paths = k2_ptyd::paths::Paths::from_home(&home2, &k2_ptyd::NAMES);
    let t = Instant::now();
    let mut old = loop {
        match k2_ptyd::client::Client::connect_owner(&paths, "previous-daemon", true) {
            Ok(c) => break c,
            Err(e) => {
                assert!(t.elapsed() < Duration::from_secs(5), "old owner: {e}");
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };
    let sid = k2_core::session::SessionId::new().to_string();
    // The child prints, asks for the cursor position (a query the previous
    // daemon never answered: it had no Term), then records the first 6
    // bytes it receives on stdin.
    let script = format!("stty raw -echo; printf 'before-restart\\033[6n'; dd bs=1 count=6 of='{}' 2>/dev/null; sleep 60", got.display());
    let pid = match old
        .request(Request::Spawn {
            sid: sid.clone(),
            argv: vec!["/bin/sh".into(), "-c".into(), script],
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cwd: None,
            cols: 80,
            rows: 24,
            ring_bytes: None,
            meta: serde_json::json!({"session_id": sid, "key": "adopt-test", "program": "/bin/sh", "durable_args": ["-c", "x"], "label": "Adopted", "label_source": "Locked"}),
            hold_pty: false,
        })
        .unwrap()
    {
        Reply::Spawned { pid, .. } => pid,
        other => panic!("{other:?}"),
    };
    // Wait until the output is in ptyd's ring, then the old daemon exits.
    let t = Instant::now();
    loop {
        let Reply::Sessions { sessions } = old.request(Request::List).unwrap() else { panic!() };
        if sessions.iter().any(|s| s.sid == sid && s.ring_end >= 18) {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "output never reached the ring");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(old);
    assert!(alive(pid));

    // B0: list, don't end.
    let fresh = k2_core::terminal::ptyd::client::Ptyd::for_home(&home2);
    let scan = k2_core::terminal::ptyd::adopt::scan_with(&fresh);
    assert_eq!(scan.skipped, None);
    let info = scan.running.iter().find(|s| s.sid == sid).expect("B0 lists the surviving session").clone();
    assert_eq!(info.pid, pid);
    assert_eq!(info.meta["key"], "adopt-test");
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(pid), "B0 must never end a surviving session");

    // B1: adopt.
    let owner = fresh.current_owner().expect("B0 left an owner connection");
    let s = k2_core::terminal::daemon_pty::DaemonPtySession::adopt(&info, owner, Duration::from_secs(5)).expect("adopt");
    assert_eq!(s.child_pid(), Some(pid), "same agent process");
    assert_eq!(s.session_id.to_string(), sid, "same SessionId");
    assert_eq!(s.label(), "Adopted");
    assert_eq!(s.backend_name(), "ptyd");
    assert!(s.visible_text_rows().iter().any(|r| r.contains("before-restart")), "Term rebuilt by replay: {:?}", s.visible_text_rows());
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(std::fs::read(&got).unwrap_or_default(), Vec::<u8>::new(), "P75: the replayed query was not answered");
    // Live input after the switch reaches the child (and nothing preceded it).
    s.write(b"abcdef".to_vec());
    assert_eq!(wait_file(&got, Duration::from_secs(5)), "abcdef");

    // KeepAgents: detach lets go; kill/Drop leave the agent running.
    assert!(s.detach());
    s.kill();
    drop(s);
    std::thread::sleep(Duration::from_millis(300));
    assert!(alive(pid), "a detached session belongs to the next daemon");

    let owner = fresh.current_owner().expect("owner");
    assert_eq!(owner.request(Request::Shutdown { end_sessions: true }).unwrap(), Reply::Ok);
    let t = Instant::now();
    while alive(pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "shutdown{{end_sessions}} ends it");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&home2);
}

/// Ends a test's own ptyd (and its sessions) and removes its home when the
/// test ends, also on a panic, so no ptyd or program outlives a failed run.
/// Best effort: on the passing path the test has already shut it down.
struct OwnPtyd {
    home: PathBuf,
}

impl Drop for OwnPtyd {
    fn drop(&mut self) {
        let paths = k2_ptyd::paths::Paths::from_home(&self.home, &k2_ptyd::NAMES);
        if let Ok(mut c) = k2_ptyd::client::Client::connect_owner(&paths, "test-cleanup", true) {
            let _ = c.request(k2_ptyd::proto::Request::Shutdown { end_sessions: true });
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Every `hist=<i>` line (i in 0..100) somewhere in the session's Term,
/// scrollback included.
fn holds_all_hist_lines(s: &DaemonPtySession) -> bool {
    let rows: Vec<String> = s.scan_rows(6000).into_iter().map(|r| r.text.trim_end().to_string()).collect();
    (0..100).all(|i| rows.iter().any(|r| r == &format!("hist={i}")))
}

/// S4 past a wrapped ring: a daemon lets go of a session (its screen is
/// saved at the ring offset it had read up to), then the program writes
/// far more than the ring holds before the next daemon comes. The saved
/// offset is gone from the ring, so the screen can't be continued exactly,
/// but its scrollback must still come back, with the whole ring replayed
/// on top. (Before, the saved screen was dropped and only the ring was
/// replayed: every line older than the ring was lost.)
///
/// A 256 KiB ring (the minimum) and about 1 MiB written while no daemon
/// reads make the wrap certain; the test checks the ring really passed the
/// saved offset, so it can't pass without proving anything.
#[test]
fn scrollback_survives_a_restart_after_the_ring_wrapped_past_the_saved_screen() {
    let _g = setup();
    use k2_ptyd::proto::{Reply, Request};
    let home3 = PathBuf::from(format!("/tmp/k2pb3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home3);
    std::fs::create_dir_all(&home3).unwrap();
    let go = home3.join("go");
    let done = home3.join("done");
    k2_ptyd::launch::spawn_detached(&ptyd_bin(), &home3, &[]).expect("launch ptyd for home3");
    let _cleanup = OwnPtyd { home: home3.clone() };
    let paths = k2_ptyd::paths::Paths::from_home(&home3, &k2_ptyd::NAMES);
    let connect = |name: &str| {
        let t = Instant::now();
        loop {
            match k2_ptyd::client::Client::connect_owner(&paths, name, true) {
                Ok(c) => break c,
                Err(e) => {
                    assert!(t.elapsed() < Duration::from_secs(5), "{name}: {e}");
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    };
    let ring_of = |c: &mut k2_ptyd::client::Client, sid: &str| -> (u64, u64) {
        let Reply::Sessions { sessions } = c.request(Request::List).unwrap() else { panic!("list") };
        let info = sessions.iter().find(|s| s.sid == sid).unwrap_or_else(|| panic!("session {sid} gone"));
        (info.ring_start, info.ring_end)
    };

    // The program: 100 history lines and bracketed paste on, then (once
    // told) ~1 MiB of 74-column lines, then `flood-done`. Short lines keep
    // the whole ring inside the Term's 5,000-line scrollback, so only the
    // ring wrap can lose hist=.
    let script = format!(
        "pad=$(head -c 60 /dev/zero | tr '\\0' x); i=0; while [ $i -lt 100 ]; do printf 'hist=%d\\r\\n' $i; i=$((i+1)); done; \
         printf '\\033[?2004h'; \
         while [ ! -e '{go}' ]; do sleep 0.05; done; \
         i=0; while [ $i -lt 15000 ]; do printf 'flood=%d %s\\r\\n' $i \"$pad\"; i=$((i+1)); done; \
         printf 'flood-done\\r\\n'; echo 1 > '{done}'; sleep 120",
        go = go.display(),
        done = done.display()
    );
    let sid = k2_core::session::SessionId::new().to_string();
    let mut spawner = connect("spawning-daemon");
    let pid = match spawner
        .request(Request::Spawn {
            sid: sid.clone(),
            argv: vec!["/bin/sh".into(), "-c".into(), script],
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cwd: None,
            cols: 80,
            rows: 24,
            ring_bytes: Some(k2_ptyd::ring::MIN_RING as u64),
            meta: serde_json::json!({"session_id": sid, "key": "wrap-test", "program": "/bin/sh", "durable_args": ["-c", "x"], "label": "Wrap", "label_source": "Locked"}),
            hold_pty: false,
        })
        .unwrap()
    {
        Reply::Spawned { pid, .. } => pid,
        other => panic!("{other:?}"),
    };
    drop(spawner);

    // Daemon 1 adopts it (ring replay) and shows the history.
    let ptyd1 = k2_core::terminal::ptyd::client::Ptyd::for_home(&home3);
    let scan = k2_core::terminal::ptyd::adopt::scan_with(&ptyd1);
    let info = scan.running.iter().find(|s| s.sid == sid).expect("daemon 1 lists the session").clone();
    let s1 = DaemonPtySession::adopt(&info, ptyd1.current_owner().expect("owner"), Duration::from_secs(5)).expect("daemon 1 adopts");
    let t = Instant::now();
    while !(holds_all_hist_lines(&s1) && s1.bracketed_paste_active()) {
        assert!(t.elapsed() < Duration::from_secs(10), "daemon 1 never showed hist=0..99: {:?}", s1.visible_text_rows());
        std::thread::sleep(Duration::from_millis(20));
    }

    // Daemon 1 lets go (a restart that keeps agents): the screen is saved.
    assert!(s1.detach());
    s1.kill();
    drop(s1);
    drop(ptyd1);
    let saved = k2_core::terminal::ptyd::snapshot::read(&sid, 80, 24).expect("detach saved the screen");
    assert!(saved.ring_offset > 0, "the saved screen covers the history");

    // No daemon now: the program writes ~1 MiB into the 256 KiB ring.
    std::fs::write(&go, b"go").unwrap();
    wait_file(&done, Duration::from_secs(60));
    let mut probe = connect("probe");
    let mut last = ring_of(&mut probe, &sid);
    let t = Instant::now();
    loop {
        assert!(t.elapsed() < Duration::from_secs(30), "the ring never settled (last {last:?})");
        std::thread::sleep(Duration::from_millis(200));
        let now = ring_of(&mut probe, &sid);
        if now == last {
            break;
        }
        last = now;
    }
    drop(probe);
    assert!(last.0 > saved.ring_offset, "the ring never passed the saved screen ({:?} vs {}); the test proves nothing", last, saved.ring_offset);

    // Daemon 2 adopts: the saved scrollback is back, the ring on top.
    let ptyd2 = k2_core::terminal::ptyd::client::Ptyd::for_home(&home3);
    let scan = k2_core::terminal::ptyd::adopt::scan_with(&ptyd2);
    let info = scan.running.iter().find(|s| s.sid == sid).expect("daemon 2 lists the session").clone();
    assert!(info.ring_start > saved.ring_offset, "listed ring {}..{} still holds the saved offset {}", info.ring_start, info.ring_end, saved.ring_offset);
    let s2 = DaemonPtySession::adopt(&info, ptyd2.current_owner().expect("owner"), Duration::from_secs(10)).expect("daemon 2 adopts");
    assert_eq!(s2.child_pid(), Some(pid), "same program");
    let t = Instant::now();
    while !s2.visible_text_rows().iter().any(|r| r == "flood-done") {
        assert!(t.elapsed() < Duration::from_secs(10), "the ring's end never reached the screen: {:?}", s2.visible_text_rows());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(holds_all_hist_lines(&s2), "the history older than the ring was lost across the restart");
    // The seam (snapshot::Snapshot::past_a_gap's policy): every saved line
    // went up whole, and the ring starts on its own row right below
    // hist=99: its first, partial line is a tail of the flood line just
    // before the first whole one (empty when the cut fell on its CR LF).
    let rows: Vec<String> = s2.scan_rows(6000).into_iter().map(|r| r.text.trim_end().to_string()).collect();
    let at = rows.iter().position(|r| r == "hist=99").expect("hist=99");
    let (fragment, first_whole) = (&rows[at + 1], &rows[at + 2]);
    let k: u64 = first_whole
        .strip_prefix("flood=")
        .and_then(|r| r.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("the line after the seam is a whole flood line: {first_whole:?}"));
    let previous = format!("flood={} {}", k - 1, "x".repeat(60));
    assert!(previous.ends_with(fragment.as_str()), "the seam line {fragment:?} is a tail of {previous:?}");
    // A mode set before the gap isn't carried over it: the lost output
    // may have turned it off (a ring-only replay never had it either).
    assert!(!s2.bracketed_paste_active(), "no mode carried over the gap");

    // Clean up: end the program and this test's ptyd.
    assert!(s2.detach());
    s2.kill();
    drop(s2);
    k2_core::terminal::ptyd::snapshot::remove(&sid);
    let owner = ptyd2.current_owner().expect("owner");
    assert_eq!(owner.request(Request::Shutdown { end_sessions: true }).unwrap(), Reply::Ok);
    let t = Instant::now();
    while alive(pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "shutdown{{end_sessions}} ends it");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&home3);
}

/// An OSC 52 copy the program made before a restart is never addressed
/// again after it: not one wholly in the replayed ring, not one inside a
/// synchronized update the parser only flushes after the live offset, and
/// not one whose terminator is the first live byte. A copy made after the
/// restart is. The new daemon doesn't wait for its replay and a viewer
/// claims at once, so a replayed copy would find a claimer to go to.
#[test]
fn copies_from_before_a_restart_are_never_sent_again() {
    let _g = setup();
    use k2_ptyd::proto::{Reply, Request};
    let home4 = PathBuf::from(format!("/tmp/k2pb4-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home4);
    std::fs::create_dir_all(&home4).unwrap();
    let go = home4.join("go");
    let done = home4.join("done");
    k2_ptyd::launch::spawn_detached(&ptyd_bin(), &home4, &[]).expect("launch ptyd for home4");
    let _cleanup = OwnPtyd { home: home4.clone() };
    let paths = k2_ptyd::paths::Paths::from_home(&home4, &k2_ptyd::NAMES);
    let t = Instant::now();
    let mut spawner = loop {
        match k2_ptyd::client::Client::connect_owner(&paths, "spawning-daemon", true) {
            Ok(c) => break c,
            Err(e) => {
                assert!(t.elapsed() < Duration::from_secs(5), "spawner: {e}");
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };
    // ~200 KB first (so the replay takes a moment), then: a whole copy; a
    // copy inside a synchronized update left open; a copy left
    // unterminated. Once told: its terminator and the end of the update,
    // then a new copy. (base64: hist-copy, sync-copy, open-copy, live-copy)
    let script = format!(
        "pad=$(head -c 2000 /dev/zero | tr '\\0' p); i=0; while [ $i -lt 100 ]; do printf '%s\\r\\n' \"$pad\"; i=$((i+1)); done; \
         printf '\\033]52;c;aGlzdC1jb3B5\\007'; \
         printf '\\033[?2026h\\033]52;c;c3luYy1jb3B5\\007'; \
         printf '\\033]52;c;b3Blbi1jb3B5'; \
         while [ ! -e '{go}' ]; do sleep 0.05; done; \
         printf '\\007\\033[?2026l'; sleep 0.3; \
         printf '\\033]52;c;bGl2ZS1jb3B5\\007'; echo 1 > '{done}'; sleep 120",
        go = go.display(),
        done = done.display()
    );
    let sid = k2_core::session::SessionId::new().to_string();
    let pid = match spawner
        .request(Request::Spawn {
            sid: sid.clone(),
            argv: vec!["/bin/sh".into(), "-c".into(), script],
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cwd: None,
            cols: 80,
            rows: 24,
            ring_bytes: None,
            meta: serde_json::json!({"session_id": sid, "key": "copy-test", "program": "/bin/sh", "durable_args": ["-c", "x"], "label": "Copy", "label_source": "Locked"}),
            hold_pty: false,
        })
        .unwrap()
    {
        Reply::Spawned { pid, .. } => pid,
        other => panic!("{other:?}"),
    };
    // Wait until everything before `go` is in the ring, then this
    // "previous daemon" is gone.
    let t = Instant::now();
    loop {
        let Reply::Sessions { sessions } = spawner.request(Request::List).unwrap() else { panic!("list") };
        if sessions.iter().any(|s| s.sid == sid && s.ring_end >= 200_000 + 90) {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(10), "the output never reached the ring");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    drop(spawner);

    let ptyd = k2_core::terminal::ptyd::client::Ptyd::for_home(&home4);
    let scan = k2_core::terminal::ptyd::adopt::scan_with(&ptyd);
    let info = scan.running.iter().find(|s| s.sid == sid).expect("the new daemon lists the session").clone();
    // No wait for the replay; a viewer claims right away.
    let s = DaemonPtySession::adopt(&info, ptyd.current_owner().expect("owner"), Duration::ZERO).expect("adopt");
    let mut rx = s.subscribe_clipboard();
    s.active_subscriber.store(7, std::sync::atomic::Ordering::SeqCst);

    std::fs::write(&go, b"go").unwrap();
    wait_file(&done, Duration::from_secs(10));
    let mut got: Vec<(u64, String)> = Vec::new();
    let t = Instant::now();
    while !got.iter().any(|(_, text)| text == "live-copy") {
        match rx.try_recv() {
            Ok(c) => got.push((c.target, c.text.to_string())),
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                assert!(t.elapsed() < Duration::from_secs(10), "the live copy never came; got {got:?}");
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("clipboard channel: {e}"),
        }
    }
    // Anything still on its way arrives meanwhile.
    std::thread::sleep(Duration::from_millis(300));
    while let Ok(c) = rx.try_recv() {
        got.push((c.target, c.text.to_string()));
    }
    assert_eq!(got, vec![(7, "live-copy".to_string())], "only the copy made after the restart, addressed to the claimer");

    assert!(s.detach());
    s.kill();
    drop(s);
    k2_core::terminal::ptyd::snapshot::remove(&sid);
    let owner = ptyd.current_owner().expect("owner");
    assert_eq!(owner.request(Request::Shutdown { end_sessions: true }).unwrap(), Reply::Ok);
    let t = Instant::now();
    while alive(pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "shutdown{{end_sessions}} ends it");
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = std::fs::remove_dir_all(&home4);
}

#[test]
fn ptyd_death_ends_sessions_without_spinning_and_ptyd_relaunches() {
    let _g = setup();
    let s = DaemonPtySession::spawn(cfg("sleep 60")).expect("spawn");
    let pid = s.child_pid().unwrap();
    let mut rx = s.subscribe_events();
    let ptyd = k2_core::terminal::ptyd::client::global().ptyd_pid().expect("ptyd pid");
    // SAFETY: killing the test's own ptyd.
    unsafe { libc::kill(ptyd, libc::SIGKILL) };
    let st = wait_child_exit(&mut rx, Duration::from_secs(10));
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(st.signal(), Some(libc::SIGHUP), "ptyd vanished → reported as a hang-up");
    }
    let t = Instant::now();
    while alive(pid) {
        assert!(t.elapsed() < Duration::from_secs(5), "the agent outlived its ptyd (master closed → SIGHUP)");
        std::thread::sleep(Duration::from_millis(20));
    }
    // P77: the closed stream must not spin the IO loop.
    let c0 = cpu_secs();
    std::thread::sleep(Duration::from_secs(1));
    let used = cpu_secs() - c0;
    assert!(used < 0.05, "IO loop spinning after EOF: {used:.3}s CPU in 1s");
    drop(s);
    // The next survive spawn launches a fresh ptyd.
    let s2 = DaemonPtySession::spawn(cfg("sleep 30")).expect("spawn after ptyd death");
    assert_eq!(s2.backend_name(), "ptyd");
    let ptyd2 = k2_core::terminal::ptyd::client::global().ptyd_pid().expect("new ptyd");
    assert_ne!(ptyd2, ptyd);
    s2.kill();
}

/// `k2-ptyd-test-agent`, built with `k2-ptyd` (`cargo build -p k2-ptyd --bins`).
fn test_agent_bin() -> PathBuf {
    k2_core::test_env::built_workspace_bin("k2-ptyd", "k2-ptyd-test-agent")
}

/// Removes this test's debug-only knobs again, also on a panic, so no
/// other test in this binary inherits them.
struct KnobsOff(&'static [&'static str]);
impl Drop for KnobsOff {
    fn drop(&mut self) {
        for k in self.0 {
            std::env::remove_var(k);
        }
    }
}

/// Soak 10-30: a program that floods output from its first instant
/// overruns ptyd's ring before the spawn's FIRST attach lands. ptyd then
/// drops the queued `attached` reply and closes the stream; the spawn used
/// to fail on that ("ptyd closed the connection") and kill a live program.
/// It must retry like the IO loop's reattach and keep the program.
///
/// A 256 KiB ring and a pause before the first attach (debug-only knobs;
/// the pause stands in for a loaded box) make the ring full and the flood
/// still running when the attach lands. Six sessions at once, each
/// flooding by the clock, then printing `flood-done`. Every spawn must
/// succeed and every program survive; at least one session must have
/// overrun (on a loaded box not all of them do).
///
/// Whether a session overruns is a race between the pause and how fast a
/// loaded box starts six programs: on a busy Mac node none had filled the
/// ring within 150 ms, and the test failed on its own setup. So when no
/// session overran, the round is run again with a longer pause and a
/// longer flood. Every round holds every spawn and every program to the
/// same checks; only "did the setup happen" is tried again, and it still
/// fails if no round overruns.
#[test]
fn a_flood_during_the_first_attach_never_fails_the_spawn() {
    let _g = setup();
    // (pause before the first attach, how long each program floods), ms.
    const ROUNDS: &[(u64, u64)] = &[(150, 1000), (500, 2000), (1500, 4000)];
    let mut tried = Vec::new();
    for (round, (pause_ms, flood_ms)) in ROUNDS.iter().enumerate() {
        let (overran, of) = first_attach_flood_round(round, *pause_ms, *flood_ms);
        eprintln!("first-attach flood, pause {pause_ms} ms: {overran} of {of} session(s) overran");
        if overran >= 1 {
            return;
        }
        tried.push(*pause_ms);
    }
    panic!("no session overran with a pause of {tried:?} ms; the test proves nothing");
}

/// One round of the test above: how many sessions overran, of how many.
fn first_attach_flood_round(round: usize, pause_ms: u64, flood_ms: u64) -> (usize, usize) {
    let agent = test_agent_bin();
    const KNOBS: &[&str] = &["K2_PTYD_TEST_RING_BYTES", "K2_PTYD_TEST_FIRST_ATTACH_DELAY_MS"];
    let off = KnobsOff(KNOBS);
    std::env::set_var("K2_PTYD_TEST_RING_BYTES", (256 * 1024).to_string());
    std::env::set_var("K2_PTYD_TEST_FIRST_ATTACH_DELAY_MS", pause_ms.to_string());
    type Spawned = (PathBuf, Result<std::sync::Arc<DaemonPtySession>, std::io::Error>);
    let spawned: Vec<Spawned> = std::thread::scope(|sc| {
        let handles: Vec<_> = (0..6)
            .map(|i| {
                let dir = home().join(format!("first-attach-{round}-{i}"));
                let _ = std::fs::remove_dir_all(&dir);
                let agent = agent.clone();
                sc.spawn(move || {
                    // Through /bin/sh: the temp-HOME spawn guard only lets
                    // system binaries start directly.
                    let r = DaemonPtySession::spawn(cfg(&format!("exec '{}' flood-for '{}' {flood_ms}", agent.display(), dir.display())));
                    (dir, r)
                })
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("spawn thread")).collect()
    });
    drop(off);
    let failed: Vec<String> = spawned.iter().filter_map(|(d, r)| r.as_ref().err().map(|e| format!("{}: {e}", d.display()))).collect();
    assert!(failed.is_empty(), "spawn failed while the program flooded its first attach ({} of {}):\n{}", failed.len(), spawned.len(), failed.join("\n"));
    let sessions: Vec<_> = spawned.into_iter().map(|(d, r)| (d, r.expect("checked above"))).collect();
    let log = k2_core::paths::k2_home_in(home()).join("logs/ptyd.log");
    let mut overran = 0;
    for (dir, s) in &sessions {
        assert_eq!(s.backend_name(), "ptyd");
        let pid: i32 = wait_file(&dir.join("pid"), Duration::from_secs(10)).trim().parse().expect("agent pid");
        assert_eq!(s.child_pid(), Some(pid), "the session holds the flooding program");
        let t = Instant::now();
        while !s.visible_text_rows().iter().any(|r| r.starts_with("flood-done")) {
            assert!(t.elapsed() < Duration::from_secs(60), "the flood's last line never reached the screen: {:?}", s.visible_text_rows());
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(alive(pid), "the flooding program died");
        assert!(s.is_child_alive(), "the session ended during the flood");
        let ptyd_log = std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display()));
        let sid = s.session_id.to_string();
        if ptyd_log.contains(&format!("overrun sid={sid}")) {
            overran += 1;
        }
        assert!(!ptyd_log.contains(&format!("exited sid={sid}")), "session {sid} ended during the flood");
    }
    let of = sessions.len();
    for (_, s) in sessions {
        s.kill();
    }
    (overran, of)
}

// ── OSC 7501 (prd-osc7501-status-v3 §5 items 4 and 5) ──────────────────

use k2_core::terminal::osc_status::{OscHint, OscHintState};

/// Wait until the session's OSC 7501 summary satisfies `ok`.
fn wait_hint(s: &DaemonPtySession, within: Duration, what: &str, ok: impl Fn(Option<OscHint>) -> bool) {
    let t = Instant::now();
    loop {
        let h = s.osc_status().summary().hint;
        if ok(h) {
            return;
        }
        assert!(t.elapsed() < within, "{what}: hint is {h:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_screen(s: &DaemonPtySession, needle: &str, within: Duration) {
    let t = Instant::now();
    while !s.visible_text_rows().iter().any(|r| r.contains(needle)) {
        assert!(t.elapsed() < within, "{needle:?} never on screen: {:?}", s.visible_text_rows());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Both backends read a live report from a fresh spawn, and the child's
/// exit clears it (a report printed just before exiting never outlives
/// the exit).
#[test]
fn a_live_report_shows_and_the_exit_clears_it_on_both_backends() {
    let _g = setup();
    for survive in [true, false] {
        let mut c = cfg("printf '\\033]7501;state=working:progress=42\\007ready'; read x; printf '\\033]7501;state=blocked:kind=permission\\007'; exit 0");
        c.survive = survive;
        let s = DaemonPtySession::spawn(c).expect("spawn");
        assert_eq!(s.backend_name(), if survive { "ptyd" } else { "in-process" });
        let mut rx = s.subscribe_events();
        wait_hint(&s, Duration::from_secs(10), "working", |h| h.map(|h| (h.state, h.progress)) == Some((OscHintState::Working, Some(42))));
        s.write(b"go\n".to_vec());
        wait_child_exit(&mut rx, Duration::from_secs(10));
        assert!(s.osc_status().is_closed(), "{}: closed at the exit", s.backend_name());
        assert_eq!(s.osc_status().summary().hint, None, "{}: the exit wins over the last report", s.backend_name());
        s.kill();
    }
}

/// Passive: a query alone gets no answer, and a query followed by DA1
/// gets exactly the ordinary DA1 answer.
#[test]
fn a_query_is_never_answered_and_da1_still_is() {
    let _g = setup();
    for survive in [true, false] {
        let out = home().join(format!("osc-q-{survive}"));
        let _ = std::fs::remove_file(&out);
        let mut c = cfg(&format!("stty raw -echo; printf '\\033]7501;?\\007\\033[c'; dd bs=1 count=5 of='{}' 2>/dev/null; sleep 30", out.display()));
        c.survive = survive;
        let s = DaemonPtySession::spawn(c).expect("spawn");
        assert_eq!(wait_file(&out, Duration::from_secs(10)), "\x1b[?6c", "{}: only the DA1 answer reached the child", s.backend_name());
        assert_eq!(s.osc_status().summary().hint, None);
        s.kill();
    }
}

/// Passive: a query alone, with nothing after it, gets no answer at all
/// (the child reads with a 2 s timeout and records what came).
#[test]
fn a_query_alone_gets_silence_on_both_backends() {
    let _g = setup();
    for survive in [true, false] {
        let out = home().join(format!("osc-silent-{survive}"));
        let _ = std::fs::remove_file(&out);
        let mut c = cfg(&format!(
            "stty raw -echo min 0 time 20; printf '\\033]7501;?\\007'; dd bs=1 count=16 of='{}' 2>/dev/null; printf 'read-done'; sleep 30",
            out.display()
        ));
        c.survive = survive;
        let s = DaemonPtySession::spawn(c).expect("spawn");
        wait_screen(&s, "read-done", Duration::from_secs(15));
        let got = std::fs::read(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
        assert!(got.is_empty(), "{}: bytes reached the child after a bare query: {got:?}", s.backend_name());
        s.kill();
    }
}

/// Adoption: a report in the replayed ring never shows; a report the
/// program prints live but before the row is restored never leaks through
/// a later refold; a live report after that shows.
#[test]
fn an_adopted_session_shows_only_reports_made_after_it_is_ready() {
    let _g = setup();
    use k2_ptyd::proto::{Reply, Request};
    let home2 = PathBuf::from(format!("/tmp/k2pb3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home2);
    std::fs::create_dir_all(&home2).unwrap();
    k2_ptyd::launch::spawn_detached(&ptyd_bin(), &home2, &[]).expect("launch ptyd for home3");
    let paths = k2_ptyd::paths::Paths::from_home(&home2, &k2_ptyd::NAMES);
    let t = Instant::now();
    let mut old = loop {
        match k2_ptyd::client::Client::connect_owner(&paths, "previous-daemon", true) {
            Ok(c) => break c,
            Err(e) => {
                assert!(t.elapsed() < Duration::from_secs(5), "old owner: {e}");
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    };
    let sid = k2_core::session::SessionId::new().to_string();
    // Before the restart: blocked. On the first line: a blocked child
    // (live, but before ready). On the second: an idle root, then working.
    let script = "printf '\\033]7501;state=blocked:kind=permission\\007before'; read a; printf '\\033]7501;state=blocked:id=child\\007one'; read b; printf '\\033]7501;state=idle\\007two'; read c; printf '\\033]7501;state=working\\007three'; sleep 60".to_string();
    match old
        .request(Request::Spawn {
            sid: sid.clone(),
            argv: vec!["/bin/sh".into(), "-c".into(), script],
            env: vec![("PATH".into(), "/usr/bin:/bin".into())],
            cwd: None,
            cols: 80,
            rows: 24,
            ring_bytes: None,
            meta: serde_json::json!({"session_id": sid, "key": "osc-adopt-test", "program": "/bin/sh", "durable_args": ["-c", "x"], "label": "Adopted", "label_source": "Locked"}),
            hold_pty: false,
        })
        .unwrap()
    {
        Reply::Spawned { .. } => {}
        other => panic!("{other:?}"),
    }
    let t = Instant::now();
    loop {
        let Reply::Sessions { sessions } = old.request(Request::List).unwrap() else { panic!() };
        if sessions.iter().any(|s| s.sid == sid && s.ring_end >= 40) {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "output never reached the ring");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(old);

    let fresh = k2_core::terminal::ptyd::client::Ptyd::for_home(&home2);
    let scan = k2_core::terminal::ptyd::adopt::scan_with(&fresh);
    let info = scan.running.iter().find(|s| s.sid == sid).expect("B0 lists it").clone();
    let owner = fresh.current_owner().expect("owner");
    let s = DaemonPtySession::adopt(&info, owner, Duration::from_secs(5)).expect("adopt");
    wait_screen(&s, "before", Duration::from_secs(5));
    assert!(!s.osc_status().is_ready(), "an adopted session waits for its row");
    assert_eq!(s.osc_status().summary().hint, None, "the replayed report never shows");

    s.write(b"1\n".to_vec());
    wait_screen(&s, "one", Duration::from_secs(5));
    assert_eq!(s.osc_status().records(), 0, "live but before ready: dropped");
    s.mark_osc_ready();
    s.write(b"2\n".to_vec());
    wait_screen(&s, "two", Duration::from_secs(5));
    let t = Instant::now();
    while s.osc_status().records() != 1 {
        assert!(t.elapsed() < Duration::from_secs(5), "the idle root was never recorded");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(s.osc_status().summary().hint, None, "the pre-ready blocked child never leaks into the fold");
    s.write(b"3\n".to_vec());
    wait_hint(&s, Duration::from_secs(5), "a live report after ready", |h| h.map(|h| h.state) == Some(OscHintState::Working));

    assert!(s.detach());
    assert!(s.osc_status().is_closed(), "a detach closes intake");
    assert_eq!(s.osc_status().summary().hint, None);
    let owner = fresh.current_owner().expect("owner");
    assert_eq!(owner.request(Request::Shutdown { end_sessions: true }).unwrap(), Reply::Ok);
    drop(s);
    let _ = std::fs::remove_dir_all(&home2);
}

/// Overrun reattach: a program floods past ptyd's ring (a 256 KiB ring,
/// debug-only knob) after a status report, so the IO loop reattaches with
/// bytes lost. The lost stretch clears every record (the pre-flood report
/// is gone), and a live report after the flood shows. The flood waits
/// until the earlier report is recorded, so the clear is really tested.
/// Rounds grow the
/// flood until one overruns, like the first-attach test above; the test
/// still fails if none does.
#[test]
fn an_overrun_reattach_clears_old_records_and_later_reports_still_show() {
    let _g = setup();
    let agent = test_agent_bin();
    let log = k2_core::paths::k2_home_in(home()).join("logs/ptyd.log");
    for (round, mib) in [24usize, 64, 128].into_iter().enumerate() {
        let off = KnobsOff(&["K2_PTYD_TEST_RING_BYTES"]);
        std::env::set_var("K2_PTYD_TEST_RING_BYTES", (256 * 1024).to_string());
        let dir = home().join(format!("osc-overrun-{round}"));
        let _ = std::fs::remove_dir_all(&dir);
        let s = DaemonPtySession::spawn(cfg(&format!(
            "printf '\\033]7501;state=blocked:kind=permission:id=pre\\007'; read gate; '{}' repaint '{}' {mib} & read x; printf '\\033]7501;state=working:id=post\\007post-done'; sleep 30",
            agent.display(),
            dir.display()
        )))
        .expect("spawn");
        drop(off);
        // The pre-flood report is held before the flood starts.
        wait_hint(&s, Duration::from_secs(10), "the pre-flood report", |h| h.map(|h| h.state) == Some(OscHintState::Waiting));
        assert_eq!(s.osc_status().records(), 1);
        let gen0 = s.osc_status().summary().gen;
        s.write(b"go\n".to_vec());
        let t = Instant::now();
        while !s.visible_text_rows().iter().any(|r| r.starts_with("repaint-done")) {
            assert!(t.elapsed() < Duration::from_secs(120), "the flood never finished: {:?}", s.visible_text_rows());
            std::thread::sleep(Duration::from_millis(20));
        }
        let sid = s.session_id.to_string();
        let ptyd_log = std::fs::read_to_string(&log).unwrap_or_else(|e| panic!("{}: {e}", log.display()));
        let overran = ptyd_log.contains(&format!("overrun sid={sid}"));
        assert!(s.is_child_alive(), "the session ended during the flood");
        if !overran {
            eprintln!("osc overrun round {round} ({mib} MiB): no overrun, trying a bigger flood");
            s.kill();
            continue;
        }
        let after = s.osc_status().summary();
        assert!(after.gen > gen0, "the overrun reattach bumped the generation ({} -> {})", gen0, after.gen);
        assert_eq!(s.osc_status().records(), 0, "the lost stretch cleared the pre-flood record");
        assert_eq!(after.hint, None);
        s.write(b"go\n".to_vec());
        wait_screen(&s, "post-done", Duration::from_secs(10));
        wait_hint(&s, Duration::from_secs(10), "the live report after the flood", |h| h.map(|h| h.state) == Some(OscHintState::Working));
        assert_eq!(s.osc_status().records(), 1, "only the post-flood record is held");
        s.kill();
        return;
    }
    panic!("no round overran; the test proves nothing");
}

/// Wait until the session's visible text holds `needle`.
fn wait_text(s: &DaemonPtySession, needle: &str, within: Duration) {
    let t = Instant::now();
    while !s.visible_text_rows().iter().any(|r| r.contains(needle)) {
        assert!(t.elapsed() < within, "{needle:?} never reached the Term: {:?}", s.visible_text_rows());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Fill a session whose child doesn't read until input is refused. Returns
/// every byte accepted, in order, and how many writes were refused.
fn fill_until_busy(s: &DaemonPtySession) -> (Vec<u8>, usize) {
    use k2_core::terminal::daemon_pty::WriteRefused;
    use k2_core::terminal::ptyd::io::INPUT_BUDGET;
    let mut accepted = Vec::new();
    let mut busy = 0usize;
    let mut n = 0u64;
    let t = Instant::now();
    while busy < 50 && t.elapsed() < Duration::from_secs(20) && accepted.len() < (64 << 20) {
        // Each chunk starts with its number: a reorder or a repeat shows.
        let mut chunk = format!("{n:08}").into_bytes();
        chunk.extend((0..(16 << 10)).map(|i| b'a' + ((n as usize + i) % 26) as u8));
        match s.try_write(chunk.clone()) {
            Ok(()) => {
                accepted.extend_from_slice(&chunk);
                n += 1;
            }
            Err(WriteRefused::Busy) => {
                busy += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => panic!("write refused for another reason: {e:?}"),
        }
        assert!(s.queued_input() <= INPUT_BUDGET, "the daemon holds {} input bytes, over its budget", s.queued_input());
    }
    (accepted, busy)
}

/// A child that stops reading its input: sustained input meets the
/// session's budget and the caller is told (busy), the daemon's queue stays
/// bounded, another session stays responsive, every accepted byte reaches
/// the child exactly once and in order when it reads again, and a kill
/// under pressure is prompt.
#[test]
fn a_child_that_stops_reading_bounds_the_daemons_input_and_says_busy() {
    let _g = setup();
    let dir = home().join(format!("stall-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let go = dir.join("go");
    let out = dir.join("out");
    let script = format!("stty raw -echo; printf ready; while [ ! -e '{}' ]; do sleep 0.05; done; exec cat > '{}'", go.display(), out.display());
    let s = DaemonPtySession::spawn(cfg(&script)).expect("spawn the stalled child");
    wait_text(&s, "ready", Duration::from_secs(10));
    let other = DaemonPtySession::spawn(DaemonPtyConfig { program: Some("cat".into()), args: vec![], ..cfg("") }).expect("spawn cat");

    let (accepted, busy) = fill_until_busy(&s);
    assert!(busy > 0, "the input budget never pushed back after {} bytes", accepted.len());
    // ptyd's budget (1 MiB), the socket and terminal buffers, and the
    // daemon's own budget (2 MiB): far below what was offered.
    assert!(accepted.len() < (16 << 20), "{} bytes accepted for a child that reads nothing", accepted.len());

    // Another session is unaffected.
    other.write(b"still-here\r".to_vec());
    wait_text(&other, "still-here", Duration::from_secs(10));

    // The child reads again: exactly the accepted bytes, in order.
    std::fs::write(&go, b"").unwrap();
    let t = Instant::now();
    loop {
        let len = std::fs::metadata(&out).map(|m| m.len() as usize).unwrap_or(0);
        if len >= accepted.len() {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(60), "the child got {len} of {} accepted bytes", accepted.len());
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(300));
    let got = std::fs::read(&out).unwrap();
    assert_eq!(got.len(), accepted.len(), "the child got more than was accepted");
    assert!(got == accepted, "the child's input differs from the accepted bytes");
    assert_eq!(s.queued_input(), 0, "nothing left queued once the child read it all");
    s.kill();
    other.kill();

    // A kill while the input is saturated is prompt.
    let stuck = DaemonPtySession::spawn(cfg("stty raw -echo; printf ready; sleep 600")).expect("spawn");
    wait_text(&stuck, "ready", Duration::from_secs(10));
    let (_, busy) = fill_until_busy(&stuck);
    assert!(busy > 0);
    // Each refusal as an I/O error, as the daemon's routes report it.
    use k2_core::terminal::daemon_pty::WriteRefused;
    // (A chunk at least as large as the ones refused: the budget has less
    // room than that left, and nothing drains while the child doesn't read.)
    let refused = stuck.try_write(vec![b'y'; 64 << 10]).expect_err("a full budget took 64 KiB");
    assert_eq!(std::io::Error::from(refused).kind(), std::io::ErrorKind::WouldBlock);
    let t = Instant::now();
    stuck.kill();
    assert!(t.elapsed() < Duration::from_secs(5), "kill under input pressure took {:?}", t.elapsed());
    assert!(!stuck.is_child_alive());
    // The saturated session's loop has ended: nothing stays queued, and a
    // writer hears Closed, not Busy.
    let t = Instant::now();
    loop {
        match stuck.try_write(b"x".to_vec()) {
            Err(WriteRefused::Closed) => break,
            other => assert!(t.elapsed() < Duration::from_secs(5), "after the kill: {other:?}"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(stuck.queued_input(), 0, "a dead session still holds input");
    assert_eq!(std::io::Error::from(WriteRefused::Closed).kind(), std::io::ErrorKind::BrokenPipe);
    assert_eq!(std::io::Error::from(WriteRefused::NotAllowed).kind(), std::io::ErrorKind::PermissionDenied);
    let _ = std::fs::remove_dir_all(&dir);
}
