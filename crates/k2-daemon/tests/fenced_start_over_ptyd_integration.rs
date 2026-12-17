//! A fenced agent's start through the real pieces: the daemon's spawn path,
//! the terminal host (k2-ptyd), the exec helper (the k2-daemon binary) and a
//! real Landlock fence. The session's variables reach its program and
//! nothing of the helper's own does; none acts on the helper.
//!
//! `K2_PTYD_BIN` names the terminal host to start: the one this tree builds
//! when unset, or a released one (an updated daemon runs beside a terminal
//! host that started before the update).
//!
//! Linux with Landlock:
//! `cargo nextest run -p k2-daemon --test fenced_start_over_ptyd_integration --run-ignored only`.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn wait_for(what: &str, f: impl Fn() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(40), "waited for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// NUL-separated `NAME=value` as `/proc/<pid>/environ` holds it.
fn environ(p: &Path) -> BTreeMap<String, String> {
    let raw = std::fs::read(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    raw.split(|b| *b == 0).filter_map(|kv| String::from_utf8_lossy(kv).split_once('=').map(|(k, v)| (k.to_string(), v.to_string()))).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "applies a real Landlock fence: run with --ignored on a Linux box with Landlock"]
async fn a_fenced_session_gets_its_environment_and_nothing_of_the_helpers() {
    k2_core::agent_fence::landlock_abi().expect("this kernel has Landlock");
    let ptyd = k2_core::test_env::workspace_bin("K2_PTYD_BIN", "k2-ptyd", "k2-ptyd");
    for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_") || k.starts_with("K5_")).collect::<Vec<_>>() {
        std::env::remove_var(k);
    }
    // Not under /tmp, whose every entry the fence would list; short enough
    // for the sockets under it.
    let temp = k2_core::test_env::TempHome::under(Path::new("/var/tmp"));
    let home: PathBuf = temp.path().to_path_buf();
    let k2 = k2_core::paths::home_in_use(&home);
    std::env::set_var("K2_PTYD_BIN", &ptyd);
    k2_core::terminal::ptyd::client::set_home_for_tests(&k2);
    k2_core::agent_cgroup::set_exec_helper(PathBuf::from(env!("CARGO_BIN_EXE_k2-daemon")));
    k2_core::db::init_for_tests();
    k2_daemon::v2_session_map::clear_for_tests();

    let project = home.join("ws/fenced");
    std::fs::create_dir_all(project.join(".k2/agent")).unwrap();
    std::fs::write(home.join("outside"), "x\n").unwrap();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT OR REPLACE INTO projects (id, path, name, agent_mode, agent_enabled, isolation_mode) VALUES ('fenced-ws', ?1, 'fenced', 'custom', 1, 'fence')",
            [project.to_string_lossy().as_ref()],
        )
        .unwrap();
    }
    k2_core::test_env::write_executable(
        &project.join("run.sh"),
        "#!/bin/sh\necho $$ > pid.txt\ncat /proc/$$/environ > environ.txt\nif read x < ../../outside; then echo read > outside.txt; else echo refused > outside.txt; fi\necho READY\nread line\n",
    );
    std::fs::write(
        project.join(".k2/agent/AGENT.md"),
        "---\nname: fenced\ntype: custom\nlaunch:\n  command: ./run.sh\n  env:\n    A_MARK: \"a=b c\"\n    LD_DEBUG: statistics\n    LD_DEBUG_OUTPUT: loader\n    EMPTY: \"\"\n    SSH_AUTH_SOCK: /session/agent\n---\n# fenced\n",
    )
    .unwrap();

    let path = project.to_string_lossy().into_owned();
    k2_daemon::canonical_session::ensure_canonical_session(&path).expect("the fenced session starts");
    let s = k2_daemon::v2_session_map::lookup_by_agent_name("fenced-ws").expect("live");
    assert_eq!(s.backend_name(), "ptyd", "the terminal host runs it: {}", k2_core::terminal::ptyd::status_line());
    let out = project.join("outside.txt");
    wait_for("the program", || out.is_file() && std::fs::read_to_string(&out).is_ok_and(|t| t.ends_with('\n')));

    assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "refused", "the program runs fenced");
    let env = environ(&project.join("environ.txt"));
    assert_eq!(env.get("A_MARK").map(String::as_str), Some("a=b c"), "{env:?}");
    assert_eq!(env.get("LD_DEBUG").map(String::as_str), Some("statistics"));
    for k in env.keys() {
        assert!(!k.starts_with(k2_core::agent_fence::ENV_SPEC), "{k} is left in the program's environment");
    }
    assert!(env.get("PATH").is_some_and(|p| !p.is_empty()) && env.get("TERM").is_some(), "{env:?}");
    assert_eq!(env.get("EMPTY").map(String::as_str), Some(""), "an empty value stays one");
    assert!(env.get("SSH_AUTH_SOCK").is_none() && env.get("TMPDIR").is_some_and(|t| t.contains("/agents/fenced-ws/tmp")), "the fence's own names win: {env:?}");
    // The session's variables reach the program only.
    let pid = s.child_pid().expect("pid");
    let script = std::fs::read_to_string(project.join("pid.txt")).unwrap().trim().to_string();
    let files: Vec<String> = std::fs::read_dir(&project).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("loader.")).collect();
    assert!(!files.is_empty(), "the setting acts on the program");
    for f in &files {
        assert!(f != &format!("loader.{pid}") || script == pid.to_string(), "the exec helper runs with its own fixed environment; session variables apply to the program only: {files:?}");
        let text = std::fs::read_to_string(project.join(f)).unwrap();
        assert_eq!(text.matches("total startup time in dynamic loader").count(), 1, "{f} (the session is {pid}): one program wrote it\n{text}");
    }
    s.kill();
}
