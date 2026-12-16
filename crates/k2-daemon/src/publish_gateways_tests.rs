use super::*;

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

const ID: &str = "0f5e7c1a-3b2d-4e6f-8a9b-1c2d3e4f5a6b";
const HOME_ID: &str = "00112233aabbccdd";

/// A helper's argv as a daemon of home `home` (None: before the stamp)
/// starts it.
fn helper_argv_of(listen: u16, upstream: u16, home: Option<&str>) -> Vec<String> {
    let mut v = vec!["/opt/k2/k2-daemon".to_string()];
    v.extend(crate::skin_gateway::helper_argv(listen, upstream, None, &FramePolicy::app_default(), ID));
    if let Some(h) = home {
        v.extend(["--home-id".to_string(), h.to_string(), "--exe-id".to_string(), "fd01:2a".to_string()]);
    }
    v
}

fn helper(pid: i32, listen: u16, upstream: u16, home: Option<&str>) -> GatewayProc {
    let argv = helper_argv_of(listen, upstream, home);
    let ident = helper_identity(&argv).expect("a helper's argv");
    GatewayProc { pid, ident, argv0: argv[0].clone(), start: 1, cgroup: None, argv }
}

fn home(port: u16) -> Home {
    Home { current: Some(PathBuf::from("/opt/k2/k2-daemon")), home_id: HOME_ID.into(), daemon_port: port, ids: [ID.to_string()].into_iter().collect() }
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

const CURRENT: Binary = Binary::Daemon { state: ExeState::Current, old: false };

fn old_binary() -> Binary {
    Binary::Daemon { state: ExeState::Other("it runs /opt/k2/k2-daemon (deleted), a binary since replaced on disk".into()), old: true }
}

/// The helper's own grammar, stricter: anything ambiguous isn't a helper.
#[test]
fn only_an_exact_helper_argv_is_a_helper() {
    let ok = helper_argv_of(8788, 41234, Some(HOME_ID));
    let id = helper_identity(&ok).expect("a helper");
    assert_eq!((id.listen_port, id.upstream_port, id.app.as_str()), (8788, 41234, ID));
    assert_eq!(id.home_id.as_deref(), Some(HOME_ID));
    assert_eq!(id.exe_id.as_deref(), Some("fd01:2a"));
    assert_eq!(helper_identity(&helper_argv_of(8788, 41234, None)).expect("unstamped").home_id, None);

    let refused = |v: Vec<String>, what: &str| assert!(helper_identity(&v).is_err(), "{what}: {v:?}");
    // A search, a trace or a wrapper that mentions the flags.
    refused(argv(&["rg", "--skin-gateway", "--app", ID, "src"]), "rg");
    refused([vec!["strace".to_string(), "-f".to_string()], ok.clone()].concat(), "strace");
    let mut wrapped = vec!["sh".to_string(), "-c".to_string(), "x".to_string()];
    wrapped.extend(ok.iter().skip(1).cloned());
    refused(wrapped, "sh -c");
    // `--` ends the helper's own flags.
    let mut dd = ok.clone();
    dd.insert(1, "--".into());
    refused(dd, "--");
    // No mode flag, or twice.
    refused(ok.iter().filter(|a| *a != "--skin-gateway").cloned().collect(), "no mode flag");
    let mut twice = ok.clone();
    twice.push("--skin-gateway".into());
    refused(twice, "mode twice");
    // A flag twice (the helper would take the last), inline or not.
    let mut dup = ok.clone();
    dup.extend(["--app".to_string(), "another".to_string()]);
    refused(dup, "--app twice");
    let mut dup_inline = ok.clone();
    dup_inline.push("--listen=127.0.0.1:9".into());
    refused(dup_inline, "--listen twice");
    // Missing, empty or bad values.
    let without = |flag: &str| -> Vec<String> {
        let i = ok.iter().position(|a| a == flag).expect("flag");
        ok.iter().enumerate().filter(|(j, _)| *j != i && *j != i + 1).map(|(_, a)| a.clone()).collect()
    };
    refused(without("--listen"), "no --listen");
    refused(without("--upstream"), "no --upstream");
    refused(without("--app"), "no --app");
    let set = |flag: &str, v: &str| -> Vec<String> {
        let mut out = ok.clone();
        let i = out.iter().position(|a| a == flag).expect("flag");
        out[i + 1] = v.to_string();
        out
    };
    refused(set("--app", ""), "empty --app");
    refused(set("--home-id", ""), "empty --home-id");
    refused(set("--home-id", "not hex"), "bad --home-id");
    refused(set("--upstream", "http://10.0.0.1:5"), "non-loopback upstream");
    refused(set("--upstream", "http://127.0.0.1:x"), "no upstream port");
    refused(set("--listen", "0.0.0.0:8788"), "non-loopback listen");
}

/// `/proc` parsing: an empty argument stays in place; the start time is
/// field 22 even when the command name has spaces and parentheses.
#[test]
fn proc_text_parses_exactly() {
    assert_eq!(split_cmdline(b"k2-daemon\0--root\0\0--app\0x\0"), argv(&["k2-daemon", "--root", "", "--app", "x"]));
    assert!(split_cmdline(b"").is_empty());
    let stat = "4242 (k2 (daemon) x) S 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 3 0 987654 1000 10";
    assert_eq!(stat_start(stat), Some((987654, false)));
    let zombie = "4242 (k2-daemon) Z 1 4242 4242 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 3 0 55 0 0";
    assert_eq!(stat_start(zombie), Some((55, true)));
}

#[test]
fn a_stamped_helper_of_this_home_is_ours_and_another_homes_is_not() {
    let live = |_: u16| true;
    assert_eq!(owner_check(&helper(42, 8788, 41234, Some(HOME_ID)), &CURRENT, &home(41234), live), Ok(ExeState::Current));
    // Stamped by this home: ours whatever it forwards to (the verdict stops it).
    assert!(owner_check(&helper(42, 8788, 50000, Some(HOME_ID)), &old_binary(), &home(41234), live).is_ok());
    // A copied or restored home: same service ids, another --home-id.
    let other = owner_check(&helper(42, 8788, 41234, Some("ffeeddccbbaa9988")), &CURRENT, &home(41234), live);
    assert!(other.as_ref().is_err_and(|e| e.contains("another home")), "{other:?}");
    // Its --app isn't a service here.
    let mut h = home(41234);
    h.ids.clear();
    assert!(owner_check(&helper(42, 8788, 41234, Some(HOME_ID)), &CURRENT, &h, live).is_err());
    // Not the daemon binary.
    assert!(owner_check(&helper(42, 8788, 41234, Some(HOME_ID)), &Binary::NotDaemon("it runs /usr/bin/rg".into()), &home(41234), live).is_err());
}

/// A helper from before the stamp: ours only when it forwards to this
/// daemon, or to a port nobody listens on any more.
#[test]
fn an_unstamped_helper_needs_this_daemons_upstream_or_a_dead_one() {
    let g = |up| helper(42, 8788, up, None);
    let nobody = |_: u16| false;
    let someone = |_: u16| true;
    assert!(owner_check(&g(41234), &old_binary(), &home(41234), someone).is_ok(), "forwards to this daemon");
    assert!(owner_check(&g(41000), &old_binary(), &home(41234), nobody).is_ok(), "its daemon is gone");
    let live = owner_check(&g(41000), &old_binary(), &home(41234), someone);
    assert!(live.as_ref().is_err_and(|e| e.contains("another live daemon")), "{live:?}");
    // Another daemon binary still on disk: another install's, unless it
    // forwards to this daemon (an install the update moved aside: a bundle
    // in the Trash or a backup).
    let elsewhere = Binary::Daemon { state: ExeState::Other("it runs /srv/other/k2-daemon".into()), old: false };
    assert!(owner_check(&g(41000), &elsewhere, &home(41234), nobody).is_err());
    assert!(owner_check(&g(41234), &elsewhere, &home(41234), nobody).is_ok(), "moved aside, forwarding here");
    assert!(owner_check(&g(41234), &CURRENT, &home(41234), nobody).is_ok());
}

#[test]
fn the_sites_own_helper_from_this_binary_is_kept() {
    let g = helper(42, 8788, 41234, Some(HOME_ID));
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Current, 41234), Verdict::Keep);
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Unknown("x".into()), 41234), Verdict::Keep);
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Current, 0), Verdict::Keep);
}

#[test]
fn a_helper_from_another_binary_is_stopped() {
    let g = helper(42, 8788, 41234, None);
    let why = "it runs /opt/k2/k2-daemon (deleted), a binary since replaced on disk".to_string();
    assert_eq!(verdict(&g, Some(&row(Some(42), 8788)), &ExeState::Other(why.clone()), 41234), Verdict::Stop(why));
}

#[test]
fn orphans_stopped_sites_and_wrong_upstreams_are_stopped() {
    let g = helper(42, 8788, 41234, Some(HOME_ID));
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
    assert_eq!(verdict(&g, None, &ExeState::Current, 41234), Verdict::NotOurs);
}

/// Ends the child and removes the folder however the test ends.
#[cfg(any(target_os = "linux", target_os = "macos"))]
struct Cleanup(Option<std::process::Child>, PathBuf);

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(c) = self.0.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = fs::remove_dir_all(&self.1);
    }
}

/// The binary check against real processes: an unrelated program is not
/// the daemon's; a daemon-named binary is current until a new file is put
/// over its path (as an update does), within the same second too.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn binary_of_tells_the_daemon_binary_and_a_replaced_one() {
    let dir = std::env::temp_dir().join(format!("k2-gw-exe-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("dir");
    let mut guard = Cleanup(None, dir.clone());
    let sleep = ["/bin/sleep", "/usr/bin/sleep"].iter().map(Path::new).find(|p| p.is_file()).expect("a sleep binary");
    let daemon = dir.join("k2-daemon");
    fs::copy(sleep, &daemon).expect("copy sleep");
    let stamp = exe_id_of(&daemon).expect("exe id");

    let proc_of = |pid: i32, exe_id: Option<String>| {
        let mut argv = helper_argv_of(8788, 41234, Some(HOME_ID));
        if let Some(i) = argv.iter().position(|a| a == "--exe-id") {
            argv[i + 1] = exe_id.clone().unwrap_or_else(|| "0:0".into());
        }
        let ident = helper_identity(&argv).expect("argv");
        GatewayProc { pid, ident, argv0: daemon.to_string_lossy().into_owned(), start: 1, cgroup: None, argv }
    };
    let wait_named = |pid: i32, want: &dyn Fn(&Binary) -> bool, g: &GatewayProc| {
        // The kernel names the new image a moment after spawn returns.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut b = binary_of(g, &daemon);
        while !want(&b) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
            b = binary_of(g, &daemon);
        }
        let _ = pid;
        b
    };

    // An unrelated program.
    let mut other = Command::new(sleep).arg("30").spawn().expect("spawn sleep");
    let g = proc_of(other.id() as i32, Some(stamp.clone()));
    let b = wait_named(g.pid, &|b| matches!(b, Binary::NotDaemon(_)), &g);
    let _ = other.kill();
    let _ = other.wait();
    assert!(matches!(b, Binary::NotDaemon(_)), "{b:?}");

    // The daemon-named binary, current.
    let child = Command::new(&daemon).arg("30").spawn().expect("spawn the copy");
    let g = proc_of(child.id() as i32, Some(stamp.clone()));
    guard.0 = Some(child);
    let b = wait_named(g.pid, &|b| *b == CURRENT, &g);
    assert_eq!(b, CURRENT);

    // A new file put over the path at once (same second): replaced.
    let tmp = dir.join("k2-daemon.new");
    fs::copy(sleep, &tmp).expect("new file");
    fs::rename(&tmp, &daemon).expect("replace in place");
    let b = binary_of(&g, &daemon);
    assert!(matches!(&b, Binary::Daemon { state: ExeState::Other(_), old: true }), "{b:?}");
}
