use super::*;

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

const ID: &str = "0f5e7c1a-3b2d-4e6f-8a9b-1c2d3e4f5a6b";

fn helper(pid: i32, listen: u16, upstream: u16) -> GatewayProc {
    let mut v = vec!["/opt/k2/k2-daemon".to_string()];
    v.extend(crate::skin_gateway::helper_argv(listen, upstream, None, &FramePolicy::app_default(), ID));
    gateway_of(pid, v, None).expect("a helper's argv")
}

fn row(pid: Option<i64>, port: i64) -> ps::PublishedService {
    ps::PublishedService {
        id: ID.into(),
        project_id: "ws".into(),
        name: "site".into(),
        cmd: ps::CMD_SKIN_SENTINEL.into(),
        cwd: "/".into(),
        port,
        expose: EXPOSE_TUNNEL.into(),
        desired: DESIRED_RUNNING.into(),
        pid,
        last_exit_code: None,
        last_started_at: Some(1),
        last_exited_at: None,
        error: None,
        created_at: 1,
        updated_at: 1,
        kind: KIND_SKIN.into(),
        skin_root: String::new(),
        frame_ancestors: String::new(),
        probe_timeout_ms: None,
        hostname_pending: false,
        dev_mem_mb: None,
        dev_cpus: None,
        dev_idle_stopped_at: None,
    }
}

#[test]
fn a_helper_is_known_by_its_mode_flag_before_any_double_dash() {
    let g = helper(42, 8788, 41234);
    assert_eq!(g.app.as_deref(), Some(ID));
    assert_eq!(g.listen_port, Some(8788));
    assert_eq!(g.upstream_port, Some(41234));
    assert!(is_gateway_argv(&argv(&["k2-daemon", "--listen", "127.0.0.1:1", "--skin-gateway"])));
    assert!(!is_gateway_argv(&argv(&["k2-daemon"])), "the daemon itself");
    assert!(!is_gateway_argv(&argv(&["k2-daemon", "--vault-run", "--", "prog", "--skin-gateway"])), "another program's argument");
    assert!(!is_gateway_argv(&argv(&["--skin-gateway"])), "argv[0] is the program");
    assert_eq!(flag_value(&argv(&["x", "--app=abc"]), "--app").as_deref(), Some("abc"));
    assert_eq!(flag_value(&argv(&["x", "--app"]), "--app"), None, "dangling flag");
    assert_eq!(port_of("http://127.0.0.1:41234/"), Some(41234));
    assert_eq!(port_of("127.0.0.1:x"), None);
}

#[test]
fn the_sites_own_helper_from_this_binary_is_kept() {
    let g = helper(42, 8788, 41234);
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Current, 41234), Verdict::Keep);
    // A binary that can't be read is kept (logged), as before.
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Unknown("x".into()), 41234), Verdict::Keep);
    // An unknown daemon port isn't held against it.
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Current, 0), Verdict::Keep);
}

#[test]
fn a_helper_from_another_binary_is_stopped() {
    let g = helper(42, 8788, 41234);
    let why = "it runs /opt/k2/k2-daemon (deleted), a binary since replaced on disk".to_string();
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Other(why.clone()), 41234), Verdict::Stop(why));
}

#[test]
fn orphans_stopped_sites_and_wrong_upstreams_are_stopped() {
    let g = helper(42, 8788, 41234);
    let stop = |v: Verdict| assert!(matches!(v, Verdict::Stop(_)), "{v:?}");
    stop(verdict(&g, Some(&row(Some(77), 8788)), &ExeState::Current, 41234));
    stop(verdict(&g, Some(&row(None, 8788)), &ExeState::Current, 41234));
    stop(verdict(&g, Some(&row(Some(42), 8790)), &ExeState::Current, 41234));
    stop(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Current, 50000));
    let mut stopped = row(Some(42), 8788);
    stopped.desired = DESIRED_STOPPED.into();
    stop(verdict(&g, Some(&stopped), &ExeState::Current, 41234));
    let mut cmd = row(Some(42), 8788);
    cmd.kind = KIND_CMD.into();
    stop(verdict(&g, Some(&cmd), &ExeState::Current, 41234));
}

#[test]
fn another_daemons_helper_is_not_ours() {
    let g = helper(42, 8788, 41234);
    assert_eq!(verdict(&g, None, &ExeState::Other("x".into()), 41234), Verdict::NotOurs);
}

/// The binary check against a real process: the file it was started
/// from is current; a file put over that path afterwards (as an update
/// does) is not, and neither is another file.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn exe_state_sees_a_binary_replaced_after_the_start() {
    let dir = std::env::temp_dir().join(format!("k2-gw-exe-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("dir");
    let sleep = ["/bin/sleep", "/usr/bin/sleep"].iter().map(Path::new).find(|p| p.is_file()).expect("a sleep binary");
    let copy = dir.join("sleep");
    fs::copy(sleep, &copy).expect("copy sleep");
    let mut child = Command::new(&copy).arg("30").spawn().expect("spawn the copy");
    let pid = child.id() as i32;
    // The kernel names the new image a moment after spawn returns.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut state = exe_state(pid, &copy);
    while state != ExeState::Current && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
        state = exe_state(pid, &copy);
    }
    assert_eq!(state, ExeState::Current);
    let other = dir.join("other");
    fs::copy(sleep, &other).expect("copy again");
    assert!(matches!(exe_state(pid, &other), ExeState::Other(_)), "{:?}", exe_state(pid, &other));
    // A new file put over the path, a second later (the Mac compares times).
    thread::sleep(Duration::from_millis(1100));
    let tmp = dir.join("sleep.new");
    fs::copy(sleep, &tmp).expect("new file");
    fs::rename(&tmp, &copy).expect("replace in place");
    let replaced = exe_state(pid, &copy);
    let _ = child.kill();
    let _ = child.wait();
    let _ = fs::remove_dir_all(&dir);
    assert!(matches!(replaced, ExeState::Other(_)), "{replaced:?}");
}
