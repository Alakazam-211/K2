//! Steward MUST 2: the fence going on ends what the agent runs without it
//! (terminals, job runs, `--cmd` services started before the switch, where
//! a set-uid `sudo` still works) before the switch says on.

use super::*;

fn entry(key: &str, cwd: Option<&str>, passport_ws: Option<&str>, nnp: Option<bool>) -> LiveEntry {
    LiveEntry { key: key.into(), cwd: cwd.map(str::to_string), passport_ws: passport_ws.map(str::to_string), nnp }
}

/// The choice on its own: the workspace's sessions (canonical key, a cwd in
/// its folder, a passport of it) that aren't provably under
/// `no_new_privs`; never another workspace's, a nested one's, or a fenced
/// one's.
#[test]
fn the_fence_ends_the_workspaces_sessions_that_run_without_it() {
    let ws = "w-fence-1";
    let canonical = crate::canonical_session::canonical_key_for(ws);
    let projects = vec!["/w/agent".to_string(), "/w/agent/inner".to_string(), "/w/other".to_string()];
    let entries = vec![
        entry(&canonical, None, None, None),
        entry("tab-unfenced", Some("/w/agent"), Some(ws), Some(false)),
        entry("tab-sub", Some("/w/agent/src"), None, Some(false)),
        entry("tab-unknown", Some("/w/agent"), Some(ws), None),
        entry("tab-fenced", Some("/w/agent"), Some(ws), Some(true)),
        entry("tab-nested", Some("/w/agent/inner"), None, Some(false)),
        entry("tab-other", Some("/w/other"), Some("w-other"), Some(false)),
        entry("tab-elsewhere", Some("/tmp"), Some(ws), Some(false)),
        entry("tab-prefix", Some("/w/agent2"), None, Some(false)),
    ];
    let mut got = sessions_to_end(&entries, ws, "/w/agent", &projects);
    got.sort();
    let mut want = vec![canonical.clone(), "tab-elsewhere".to_string(), "tab-sub".to_string(), "tab-unfenced".to_string(), "tab-unknown".to_string()];
    want.sort();
    assert_eq!(got, want);
    // A workspace with no folder: its canonical key and its passports only.
    let got = sessions_to_end(&entries, ws, "", &projects);
    assert!(got.contains(&canonical) && got.contains(&"tab-elsewhere".to_string()) && !got.contains(&"tab-sub".to_string()), "{got:?}");
    // No workspace id: nothing by passport.
    assert!(sessions_to_end(&[entry("tab-x", Some("/tmp"), Some(""), Some(false))], "", "", &projects).is_empty());
}

fn spawn_cat(cwd: &std::path::Path) -> std::sync::Arc<k2_core::terminal::DaemonPtySession> {
    k2_core::terminal::DaemonPtySession::spawn(k2_core::terminal::DaemonPtyConfig {
        session_id: k2_core::session::SessionId::new(),
        cols: 80,
        rows: 24,
        cwd: Some(cwd.to_path_buf()),
        program: Some("/bin/cat".to_string()),
        args: vec![],
        durable_args: None,
        env: Default::default(),
        drain_on_exit: true,
        label: String::new(),
        label_source: k2_core::terminal::LabelSource::Pty,
        sandbox: k2_core::terminal::SandboxSpec::Passthrough,
        cell_uid: None,
        overlay: None,
        survive: false,
        ptyd_meta: None,
        isolation: None,
    })
    .expect("spawn a live session")
}

fn wait_dead(s: &k2_core::terminal::DaemonPtySession) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < until {
        if !s.is_child_alive() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// On live sessions and a live job run: the workspace's session without the
/// fence is ended (gone from the map, its process dead) and its job run is
/// asked to stop; another folder's session stays; a session under
/// `no_new_privs` stays. (A runtime: registering a session starts its
/// activity observer.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn end_unfenced_ends_live_sessions_and_stops_job_runs() {
    // A temp home: the passport store is read for each session's workspace.
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let base = std::env::temp_dir().join(format!("k2-fence-on-{}", uuid::Uuid::new_v4().simple()));
    let (folder, other) = (base.join("agent"), base.join("other"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let ws = format!("w-{}", uuid::Uuid::new_v4().simple());
    let short = &ws[2..10];
    let (mine_key, other_key) = (format!("tab-fence-mine-{short}"), format!("tab-fence-other-{short}"));
    let mine = spawn_cat(&folder);
    let theirs = spawn_cat(&other);
    crate::v2_session_map::register(mine_key.clone(), mine.clone());
    crate::v2_session_map::register(other_key.clone(), theirs.clone());

    // Under no_new_privs (fenced): nothing ends.
    let kept = end_unfenced(&ws, &folder.to_string_lossy(), "test", false, &|_| Some(true));
    assert!(kept.sessions.is_empty() && kept.failed.is_empty(), "{kept:?}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&mine_key).is_some());

    // A job run in flight for the workspace.
    let job = format!("job-{short}");
    let run = format!("run-{short}");
    let live = crate::jobs::claim(crate::jobs::Live {
        job_id: job.clone(),
        run_id: run.clone(),
        workspace_id: ws.clone(),
        name: "nightly".into(),
        session_id: format!("job-{run}"),
        stop: std::sync::atomic::AtomicU8::new(crate::jobs::STOP_NONE),
    })
    .expect("the job's slot");

    // Can't be told: ended (fail closed).
    let ended = end_unfenced(&ws, &folder.to_string_lossy(), "test", true, &|_| None);
    let other_left = crate::v2_session_map::lookup_by_agent_name(&other_key).is_some();
    crate::v2_session_map::unregister(&other_key);
    crate::jobs::release(&job, &run);
    assert_eq!(ended.sessions, vec![mine_key.clone()], "{ended:?}");
    assert!(crate::v2_session_map::lookup_by_agent_name(&mine_key).is_none(), "gone from the map");
    assert!(wait_dead(&mine), "its process was ended");
    assert!(other_left, "another folder's session stays");
    assert_eq!(ended.job_runs, vec![run.clone()], "{ended:?}");
    assert_eq!(live.stop.load(std::sync::atomic::Ordering::SeqCst), crate::jobs::STOP_KILL, "the run was asked to stop");
    assert!(ended.failed.is_empty(), "{ended:?}");
    let _ = std::fs::remove_dir_all(&base);
}

/// `no_new_privs` as the kernel says it: a child started under it reads
/// `Some(true)`; one started without it reads as this process does.
#[cfg(target_os = "linux")]
#[test]
fn no_new_privs_reads_the_kernels_word() {
    use std::os::unix::process::CommandExt;
    let mut with = std::process::Command::new("/bin/sleep");
    with.arg("30");
    // SAFETY: prctl in the child before exec.
    unsafe {
        with.pre_exec(|| {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut with = with.spawn().expect("sleep under no_new_privs");
    let mut without = std::process::Command::new("/bin/sleep").arg("30").spawn().expect("sleep");
    let own = std::fs::read_to_string("/proc/self/status").expect("/proc/self/status");
    let own = own.lines().find_map(|l| l.strip_prefix("NoNewPrivs:")).expect("NoNewPrivs line").trim() == "1";
    let a = no_new_privs(Some(with.id() as i32));
    let b = no_new_privs(Some(without.id() as i32));
    let _ = with.kill();
    let _ = without.kill();
    let _ = with.wait();
    let _ = without.wait();
    assert_eq!(a, Some(true));
    assert_eq!(b, Some(own));
    assert_eq!(no_new_privs(None), None);
    assert_eq!(no_new_privs(Some(i32::MAX)), None, "no such process");
}

/// The switch itself: on ends what runs without the fence before its
/// answer (and keeps sweeping after), and a part it couldn't end is a
/// failure, never an `ok` on.
#[test]
fn the_fence_switch_ends_before_it_reports_on() {
    let side = include_str!("sidecar_routes.rs");
    let body = &side[side.find("fn set_fence(").expect("the fence switch")..];
    let body = &body[..body.find("\n}\n").expect("its end")];
    let update = body.find("UPDATE projects SET isolation_mode").expect("the write");
    let end = body.find("crate::agent_isolation::end_unfenced(&ws.id, &ws.path,").expect("set_fence ends what runs unfenced");
    let later = body.find("crate::agent_isolation::end_unfenced_later(").expect("and sweeps again later");
    let failed = body.find("if !ended.failed.is_empty() {").expect("a failure is an error");
    let on = body.find("\"fence\": true,").expect("the on answer");
    assert!(update < end && end < later && later < on && end < failed && failed < on, "write, end, sweep, then answer on");
    assert!(body[end..].contains("&crate::agent_isolation::no_new_privs"), "the daemon reads the kernel's no_new_privs");
}
