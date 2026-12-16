//! 0.47.6: a `--skin` site's helper (`k2-daemon --skin-gateway`) follows
//! the daemon's lifecycle, and only a process positively this home's helper
//! is ever stopped or adopted. A helper an earlier daemon of this home left
//! that this one must not adopt (another binary, an orphan on the site's
//! port, a stopped site's) is stopped at the start and the site runs again
//! from this binary, once, on its port; the site's own helper from this
//! binary is kept; another home's helper with the same service id, an
//! unstamped one forwarding to another live daemon, a copy of the binary
//! under another name and a recycled pid are left alone; a quit stops this
//! home's helpers and nothing else.
//!
//! Field finding: a helper on a binary an update had deleted, 54 days old,
//! still serving its site, because the start re-adopted any live helper.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use k2_core::published_services::{self as ps, DESIRED_RUNNING, DESIRED_STOPPED};
use k2_daemon::publish_runtime::{self as pr, gateways};
use k2_daemon::test_harness;
use rusqlite::params;

const OWNER_TOKEN: &str = "owner-token-gateway-lifecycle";
const NAME: &str = "agents";
const OTHER_HOME: &str = "ffeeddccbbaa9988";

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

/// Every wait here polls for its condition until this deadline (never a
/// fixed sleep): long enough for a loaded node, met at once when it holds.
const WAIT_MS: u64 = 60_000;

/// Children this test started and hasn't reaped: killed on the way out, a
/// panic too (an unreaped child's pid can't have been reused).
static SPAWNED: StdMutex<Vec<u32>> = StdMutex::new(Vec::new());

fn track(c: &Child) {
    SPAWNED.lock().unwrap_or_else(|e| e.into_inner()).push(c.id());
}

fn untrack(pid: u32) {
    SPAWNED.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != pid);
}

fn kill_tracked() {
    for pid in SPAWNED.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
        // SAFETY: a signal to this process's own unreaped child.
        unsafe {
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
}

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

/// Temp `HOME` (and no home override); on the way out (a panic too) every
/// helper this process started is killed and the env restored.
fn with_temp_home<F: FnOnce(&Path)>(f: F) {
    struct Restore {
        prev: Vec<(&'static str, Option<std::ffi::OsString>)>,
        tmp: PathBuf,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            kill_tracked();
            pr::kill_all_live_children();
            for (name, val) in self.prev.drain(..) {
                match val {
                    Some(v) => std::env::set_var(name, v),
                    None => std::env::remove_var(name),
                }
            }
            let _ = std::fs::remove_dir_all(&self.tmp);
        }
    }
    const NAMES: [&str; 8] = [
        "HOME",
        "K2_TEST_GATEWAY_SIGNALS",
        "K2_HOME_OVERRIDE",
        "K5_HOME_OVERRIDE",
        "K2_SKIN_GATEWAY_EXE",
        "K2_PUBLISH_HELPER_EXIT_WITH_PARENT",
        "K2_PUBLISH_PROBE_MS",
        "K2_PUBLISH_NEW_SKIN",
    ];
    let tmp = std::env::temp_dir().join(format!("k2-gwl-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).expect("temp HOME");
    let _restore = Restore { prev: NAMES.iter().map(|n| (*n, std::env::var_os(n))).collect(), tmp: tmp.clone() };
    std::env::set_var("HOME", &tmp);
    for n in ["K2_HOME_OVERRIDE", "K5_HOME_OVERRIDE", "K2_SKIN_GATEWAY_EXE", "K2_TEST_GATEWAY_SIGNALS"] {
        std::env::remove_var(n);
    }
    std::env::set_var("K2_PUBLISH_HELPER_EXIT_WITH_PARENT", "1");
    // The daemon's startup grace for a helper: generous, so a busy test
    // node starting a helper slowly isn't a failed publish.
    std::env::set_var("K2_PUBLISH_PROBE_MS", &WAIT_MS.to_string());
    // Only this debug switch still makes a new --skin site.
    std::env::set_var("K2_PUBLISH_NEW_SKIN", "allow");
    f(&tmp);
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

fn port_up(port: u16) -> bool {
    TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().expect("addr"), Duration::from_millis(200)).is_ok()
}

fn wait_until(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    f()
}

/// (status, body) of one plain HTTP/1.1 request.
fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(20))).expect("timeout");
    let req = match body {
        Some(b) => format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"),
    };
    s.write_all(req.as_bytes()).expect("write");
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

/// A workspace and a running `--skin` site on `gport`: (workspace id, service id).
fn publish_site(dport: u16, home: &Path, gport: u16) -> (String, String) {
    let ws = uuid::Uuid::new_v4().to_string();
    let path = home.join(format!("ws-{}", &ws[..8]));
    std::fs::create_dir_all(&path).expect("ws dir");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
            params![ws, format!("gwl{}", &ws[..8]), path.to_string_lossy()],
        )
        .expect("project");
    }
    let (status, body) = http(
        dport,
        "POST",
        &format!("/cli/publish/run?token={OWNER_TOKEN}"),
        Some(&format!(r#"{{"name":"{NAME}","skin":true,"port":{gport},"project":"{}","noTunnel":true}}"#, path.to_string_lossy())),
    );
    assert_eq!(status, 200, "publish --skin: {body}");
    let v: serde_json::Value = serde_json::from_str(&body).expect("json");
    let id = v["id"].as_str().expect("service id").to_string();
    assert!(wait_until(WAIT_MS, || port_up(gport)), "the site's helper listens on {gport}");
    (ws, id)
}

fn row(ws: &str) -> ps::PublishedService {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ps::get_by_project_name(&conn, ws, NAME).expect("db").expect("the site's row")
}

fn set_row_pid(ws: &str, pid: Option<i64>) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    ps::set_runtime(&conn, ws, NAME, pid, None, None).expect("set pid");
}

/// What a restart leaves: the daemon's own helper ended and forgotten, so
/// the test can put a process of its choosing on the port.
fn drop_daemons_helper(gport: u16) {
    pr::kill_all_live_children();
    assert!(wait_until(WAIT_MS, || !port_up(gport)), "the daemon's helper let go of {gport}");
}

fn spawn_retrying(cmd: &mut Command, exe: &Path) -> Child {
    let mut tries = 0;
    loop {
        match cmd.spawn() {
            Ok(c) => return c,
            // A binary copied a moment ago: another thread's fork may still
            // hold its write handle (ETXTBSY) for an instant.
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("spawn {}: {e}", exe.display()),
        }
    }
}

/// A helper as a daemon starts one: from `exe`, in its own session, for
/// service `id` on `gport`, forwarding to `upstream`, with `stamp` (None:
/// as before 0.47.6). `ws` gives the row's frame policy.
fn spawn_helper(exe: &Path, gport: u16, upstream: u16, ws: Option<&str>, id: &str, stamp: Option<Vec<String>>) -> Child {
    let stored = ws.map(|w| row(w).frame_ancestors).unwrap_or_default();
    let frame = k2_core::frame_policy::FramePolicy::from_stored(&stored).expect("frame policy");
    let mut args = k2_daemon::skin_gateway::helper_argv(gport, upstream, None, &frame, id);
    args.extend(stamp.unwrap_or_default());
    let mut cmd = Command::new(exe);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid only, between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = spawn_retrying(&mut cmd, exe);
    track(&child);
    // A Mac checks a freshly copied binary's signature at its first start,
    // which takes seconds on a busy machine.
    assert!(wait_until(WAIT_MS, || port_up(gport)), "the helper listens on {gport}");
    child
}

/// This home's stamps for a helper started from `exe`.
fn ours(exe: &Path) -> Option<Vec<String>> {
    Some(gateways::stamp_args(exe))
}

/// Another home's (a copied or restored home: the same service ids).
fn another_homes(exe: &Path) -> Option<Vec<String>> {
    let mut v = gateways::stamp_args(exe);
    v[1] = OTHER_HOME.into();
    Some(v)
}

/// Waits for `child` to end (it is this process's, so reap it).
fn ended(child: &mut Child) -> bool {
    let done = wait_until(WAIT_MS, || matches!(child.try_wait(), Ok(Some(_))));
    if done {
        untrack(child.id());
    }
    done
}

fn running(child: &mut Child) -> bool {
    matches!(child.try_wait(), Ok(None))
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
    untrack(child.id());
}

/// The helpers serving `id` on `port`.
fn helpers_on(id: &str, port: u16) -> Vec<gateways::GatewayProc> {
    gateways::gateway_processes().into_iter().filter(|g| g.app() == id && g.ident.listen_port == port).collect()
}

fn daemon_exe() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_k2-daemon"))
}

fn copy_exe(to: &Path) {
    std::fs::create_dir_all(to.parent().expect("dir")).expect("dir");
    std::fs::copy(daemon_exe(), to).expect("copy the binary");
}

/// The field case: the site's recorded helper, from before the stamp, runs
/// a binary an update has since replaced at the same path. The start stops
/// it and runs the site from the new binary, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helper_on_a_replaced_binary_is_replaced_at_the_start() {
    let _g = lock();
    with_temp_home(|home| {
        // The daemon starts helpers from this path (as an install does).
        let installed = home.join("install").join("k2-daemon");
        copy_exe(&installed);
        std::env::set_var("K2_SKIN_GATEWAY_EXE", &installed);
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);

        // An older daemon's helper, unstamped, from the installed binary;
        // then the update puts a new file over that path.
        let mut old = spawn_helper(&installed, gport, dport, Some(&ws), &id, None);
        let old_pid = i64::from(old.id());
        set_row_pid(&ws, Some(old_pid));
        let staged = home.join("install").join("k2-daemon.new");
        copy_exe(&staged);
        std::fs::rename(&staged, &installed).expect("the update");

        pr::boot_desired_running();

        assert!(ended(&mut old), "the replaced binary's helper was stopped");
        let r = row(&ws);
        let new_pid = r.pid.expect("the site runs again");
        assert_ne!(new_pid, old_pid, "a new helper");
        assert_eq!(r.error, None, "no bind clash: {:?}", r.error);
        assert!(wait_until(WAIT_MS, || port_up(gport)), "the site answers on {gport}");
        let (status, body) = http(gport, "GET", "/login", None);
        assert_eq!(status, 200, "the App's web answers: {body}");
        let now = helpers_on(&id, gport);
        assert_eq!(now.len(), 1, "one helper for the site: {now:?}");
        assert_eq!(i64::from(now[0].pid), new_pid);
        assert_eq!(now[0].ident.home_id.as_deref(), Some(gateways::home_id().as_str()), "stamped with this home");
        assert_eq!(gateways::binary_of(&now[0], &installed), gateways::Binary::Daemon { state: gateways::ExeState::Current, old: false });
        assert_eq!(now[0].ident.upstream_port, dport);
        drop(daemon);
    });
}

/// The Mac upgrade from a build before the stamp: the update replaces the
/// app bundle, so the old helpers run a binary moved aside (the old bundle
/// in the Trash or a backup, or renamed) or deleted, and the new binary is
/// at another path. Each old helper is stopped and its site runs once,
/// stamped, from the new bundle. The same on Linux (an install moved aside).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn helpers_of_a_moved_or_deleted_app_bundle_are_replaced() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let apps = home.join("Applications");
        let moved_bundle = apps.join("K2.app");
        let deleted_bundle = apps.join("K5-old.app");
        let bin_in = |bundle: &Path| bundle.join("Contents").join("MacOS").join("k2-daemon");
        copy_exe(&bin_in(&moved_bundle));
        copy_exe(&bin_in(&deleted_bundle));

        let aport = k2_core::test_env::loopback_test_port();
        let (aws, aid) = publish_site(dport, home, aport);
        drop_daemons_helper(aport);
        let bport = k2_core::test_env::loopback_test_port();
        let (bws, bid) = publish_site(dport, home, bport);
        drop_daemons_helper(bport);
        let mut old_a = spawn_helper(&bin_in(&moved_bundle), aport, dport, Some(&aws), &aid, None);
        let mut old_b = spawn_helper(&bin_in(&deleted_bundle), bport, dport, Some(&bws), &bid, None);
        set_row_pid(&aws, Some(i64::from(old_a.id())));
        set_row_pid(&bws, Some(i64::from(old_b.id())));

        // The update: the new bundle in place, the old one moved to the
        // Trash, the other one gone.
        let new_bundle = apps.join("K5.app");
        copy_exe(&bin_in(&new_bundle));
        let trash = home.join(".Trash");
        std::fs::create_dir_all(&trash).expect("trash");
        std::fs::rename(&moved_bundle, trash.join("K2.app")).expect("move the old bundle");
        std::fs::remove_dir_all(&deleted_bundle).expect("delete the other bundle");
        std::env::set_var("K2_SKIN_GATEWAY_EXE", bin_in(&new_bundle));

        pr::boot_desired_running();

        assert!(ended(&mut old_a), "the moved bundle's helper was stopped");
        assert!(ended(&mut old_b), "the deleted bundle's helper was stopped");
        for (ws, id, port) in [(&aws, &aid, aport), (&bws, &bid, bport)] {
            let r = row(ws);
            assert_eq!(r.error, None, "no bind clash: {:?}", r.error);
            assert!(wait_until(WAIT_MS, || port_up(port)), "the site answers on {port}");
            assert_eq!(http(port, "GET", "/login", None).0, 200);
            let now = helpers_on(id, port);
            assert_eq!(now.len(), 1, "{now:?}");
            assert_eq!(Some(i64::from(now[0].pid)), r.pid);
            assert_eq!(now[0].ident.home_id.as_deref(), Some(gateways::home_id().as_str()));
            assert_eq!(
                gateways::binary_of(&now[0], &bin_in(&new_bundle)),
                gateways::Binary::Daemon { state: gateways::ExeState::Current, old: false }
            );
        }
        drop(daemon);
    });
}

/// An orphan of this home on the site's port (the row's pid is gone) was a
/// "bind clash" that left it serving: now it is replaced. A stopped site's
/// helper is stopped. Left alone: another home's helper with the same
/// service id, an unstamped one forwarding to another live daemon, and a
/// copy of the daemon binary under another name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_this_homes_helpers_are_stopped_at_the_start() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let exe = daemon_exe();

        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);
        let mut orphan = spawn_helper(&exe, gport, dport, Some(&ws), &id, ours(&exe));
        set_row_pid(&ws, None);

        let sport = k2_core::test_env::loopback_test_port();
        let (sws, sid) = publish_site(dport, home, sport);
        drop_daemons_helper(sport);
        let mut stale = spawn_helper(&exe, sport, dport, Some(&sws), &sid, ours(&exe));
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            ps::set_desired(&conn, &sws, NAME, DESIRED_STOPPED).expect("stop the site");
        }
        set_row_pid(&sws, Some(i64::from(stale.id())));

        // Another home's helper for the same service id (a copied home).
        let hport = k2_core::test_env::loopback_test_port();
        let mut other_home = spawn_helper(&exe, hport, dport, Some(&ws), &id, another_homes(&exe));
        // An unstamped helper for the same id forwarding to another live daemon.
        let other_daemon = TcpListener::bind("127.0.0.1:0").expect("another daemon");
        let uport = k2_core::test_env::loopback_test_port();
        let mut other_upstream = spawn_helper(&exe, uport, other_daemon.local_addr().expect("addr").port(), Some(&ws), &id, None);
        // Another home's unstamped helper for the same id while its daemon
        // is briefly down (its upstream answers nothing): not provably ours.
        let down = TcpListener::bind("127.0.0.1:0").expect("a port");
        let down_port = down.local_addr().expect("addr").port();
        drop(down);
        let dport2 = k2_core::test_env::loopback_test_port();
        let mut other_down = spawn_helper(&exe, dport2, down_port, Some(&ws), &id, None);
        // A copy of the binary under another name, stamped as ours.
        let renamed = home.join("elsewhere").join("not-the-daemon");
        copy_exe(&renamed);
        let rport = k2_core::test_env::loopback_test_port();
        let mut renamed_one = spawn_helper(&renamed, rport, dport, Some(&ws), &id, ours(&exe));

        pr::boot_desired_running();

        assert!(ended(&mut orphan), "the orphan was stopped");
        let r = row(&ws);
        assert_eq!(r.error, None, "no bind clash: {:?}", r.error);
        let new_pid = r.pid.expect("the site runs again");
        assert!(wait_until(WAIT_MS, || port_up(gport)), "the site answers");
        assert_eq!(http(gport, "GET", "/login", None).0, 200);
        let now = helpers_on(&id, gport);
        assert_eq!(now.len(), 1, "{now:?}");
        assert_eq!(i64::from(now[0].pid), new_pid);

        assert!(ended(&mut stale), "the stopped site's helper was stopped");
        assert!(!port_up(sport), "nothing serves the stopped site");
        assert_eq!(row(&sws).desired, DESIRED_STOPPED, "the site stays stopped");

        assert!(running(&mut other_home) && port_up(hport), "another home's helper is left running");
        assert!(running(&mut other_upstream) && port_up(uport), "another live daemon's helper is left running");
        assert!(running(&mut renamed_one) && port_up(rport), "another program is left running");
        assert!(running(&mut other_down) && port_up(dport2), "an unstamped helper whose daemon is down is left running");
        // A quit leaves all of them too.
        gateways::stop_skin_helpers_on_quit();
        assert!(running(&mut other_home) && running(&mut other_upstream) && running(&mut renamed_one) && running(&mut other_down), "a quit stops only this home's");
        stop(other_down);
        stop(other_home);
        stop(other_upstream);
        stop(renamed_one);
        drop(other_daemon);
        drop(daemon);
    });
}

/// A recorded pid that now belongs to an unrelated process is never
/// adopted or signalled: with something else on the port the site reports
/// a bind clash; with the port free the site starts again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recycled_pid_is_never_adopted_or_signalled() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);

        let sleep = ["/bin/sleep", "/usr/bin/sleep"].iter().map(Path::new).find(|p| p.is_file()).expect("a sleep binary");
        let mut unrelated = Command::new(sleep).arg("60").spawn().expect("spawn sleep");
        track(&unrelated);
        set_row_pid(&ws, Some(i64::from(unrelated.id())));

        // Something else listens on the site's port.
        let squatter = TcpListener::bind(("127.0.0.1", gport)).expect("bind the site's port");
        pr::boot_desired_running();
        assert!(running(&mut unrelated), "the unrelated process was not signalled");
        let r = row(&ws);
        assert!(r.error.as_deref().is_some_and(|e| e.contains("bind clash")), "{:?}", r.error);
        assert!(!pr::live_children().iter().any(|(_, _, p)| i64::from(*p) == i64::from(unrelated.id())), "not adopted");
        assert!(helpers_on(&id, gport).is_empty());
        drop(squatter);

        // The port is free: the site starts; the unrelated process stays.
        set_row_pid(&ws, Some(i64::from(unrelated.id())));
        pr::boot_desired_running();
        assert!(running(&mut unrelated), "still not signalled");
        assert!(wait_until(WAIT_MS, || port_up(gport)), "the site runs again");
        assert_eq!(http(gport, "GET", "/login", None).0, 200);
        assert_eq!(helpers_on(&id, gport).len(), 1);
        stop(unrelated);
        drop(daemon);
    });
}

/// The site's own helper from this binary is kept by the start (guests
/// stay signed in across a restart); a quit stops it and leaves another
/// home's; the row still wants it running and the next start brings it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_the_helper_and_a_quit_stops_only_this_homes() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let exe = daemon_exe();
        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);
        // As a restart finds it: this binary's helper, recorded, not held.
        let mut kept = spawn_helper(&exe, gport, dport, Some(&ws), &id, ours(&exe));
        let kept_pid = i64::from(kept.id());
        set_row_pid(&ws, Some(kept_pid));
        let hport = k2_core::test_env::loopback_test_port();
        let mut other_home = spawn_helper(&exe, hport, dport, Some(&ws), &id, another_homes(&exe));

        pr::boot_desired_running();
        assert_eq!(row(&ws).pid, Some(kept_pid), "the same helper");
        assert!(running(&mut kept), "kept running");
        assert_eq!(helpers_on(&id, gport).len(), 1);

        assert!(gateways::has_live_skin_helpers(), "the start re-adopted it");
        let n = gateways::stop_skin_helpers_on_quit();
        assert_eq!(n, 1, "one helper stopped");
        assert!(ended(&mut kept), "a quit stops it");
        assert!(wait_until(WAIT_MS, || !port_up(gport)));
        assert_eq!(row(&ws).desired, DESIRED_RUNNING, "the site still wants to run");
        assert!(helpers_on(&id, gport).is_empty());
        assert!(running(&mut other_home) && port_up(hport), "another home's helper outlives this home's quit");

        pr::boot_desired_running();
        assert!(wait_until(WAIT_MS, || port_up(gport)), "the next start runs it again");
        assert_eq!(http(gport, "GET", "/login", None).0, 200);
        assert_eq!(helpers_on(&id, gport).len(), 1);
        stop(other_home);
        drop(daemon);
    });
}

/// A verified stale helper that can't be shown to have ended (here: no
/// signal is sent, a switch only test builds honour) keeps its site in a clear state:
/// the row keeps its pid and says "couldn't stop the old gateway", nothing
/// adopts it or starts a second one beside it, and a stop reports the
/// failure instead of success. Once it can be stopped, a stop succeeds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helper_that_wont_stop_is_never_adopted_or_reported_stopped() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let exe = daemon_exe();
        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);
        // This home's helper, but forwarding to another port: stale.
        let gone = TcpListener::bind("127.0.0.1:0").expect("a port");
        let gone_port = gone.local_addr().expect("addr").port();
        drop(gone);
        let mut stale = spawn_helper(&exe, gport, gone_port, Some(&ws), &id, ours(&exe));
        let stale_pid = i64::from(stale.id());
        set_row_pid(&ws, Some(stale_pid));
        std::env::set_var("K2_TEST_GATEWAY_SIGNALS", "off");

        pr::boot_desired_running();
        assert!(running(&mut stale), "not stopped (no signal was sent)");
        let r = row(&ws);
        assert_eq!(r.pid, Some(stale_pid), "the row keeps its pid");
        assert!(r.error.as_deref().is_some_and(|e| e.contains("couldn't stop the old gateway")), "{:?}", r.error);
        assert!(!pr::live_children().iter().any(|(_, _, p)| i64::from(*p) == stale_pid), "not adopted");
        assert_eq!(helpers_on(&id, gport).len(), 1, "no second helper beside it");

        let err = pr::stop(&ws, NAME).expect_err("a stop that didn't finish is no success");
        assert!(err.message.contains("couldn't stop the old gateway"), "{}", err.message);
        assert!(running(&mut stale));
        let r = row(&ws);
        assert_eq!(r.pid, Some(stale_pid), "still recorded for the next stop");
        assert_eq!(r.desired, DESIRED_STOPPED, "the owner's stop holds: not restarted");

        std::env::remove_var("K2_TEST_GATEWAY_SIGNALS");
        pr::stop(&ws, NAME).expect("now it stops");
        assert!(ended(&mut stale), "stopped");
        assert!(!port_up(gport));
        drop(daemon);
    });
}
