//! 0.47.6: a `--skin` site's helper (`k2-daemon --skin-gateway`) follows
//! the daemon's lifecycle. A helper an earlier daemon left that this one
//! must not adopt (another binary, an orphan on the site's port, a stopped
//! site's) is stopped at the start and the site runs again from this
//! binary, once, on its port; the site's own helper from this binary is
//! kept; another daemon's is left alone; a quit stops them.
//!
//! Field finding: a helper on a binary an update had deleted, 54 days old,
//! still serving its site, because the start re-adopted any live helper.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use k2_core::published_services::{self as ps, DESIRED_RUNNING, DESIRED_STOPPED};
use k2_daemon::publish_runtime::{self as pr, gateways};
use k2_daemon::test_harness;
use rusqlite::params;

const OWNER_TOKEN: &str = "owner-token-gateway-lifecycle";
const NAME: &str = "agents";

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

/// Temp `HOME`; on the way out (a panic too) every helper this process
/// started is killed and the env restored.
fn with_temp_home<F: FnOnce(&std::path::Path)>(f: F) {
    struct Restore {
        prev: Vec<(&'static str, Option<std::ffi::OsString>)>,
        tmp: PathBuf,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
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
    const NAMES: [&str; 4] = ["HOME", "K2_PUBLISH_HELPER_EXIT_WITH_PARENT", "K2_PUBLISH_PROBE_MS", "K2_PUBLISH_NEW_SKIN"];
    let tmp = std::env::temp_dir().join(format!("k2-gwl-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).expect("temp HOME");
    let _restore = Restore { prev: NAMES.iter().map(|n| (*n, std::env::var_os(n))).collect(), tmp: tmp.clone() };
    std::env::set_var("HOME", &tmp);
    std::env::set_var("K2_PUBLISH_HELPER_EXIT_WITH_PARENT", "1");
    std::env::set_var("K2_PUBLISH_PROBE_MS", "8000");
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
fn publish_site(dport: u16, home: &std::path::Path, gport: u16) -> (String, String) {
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
    assert!(wait_until(8000, || port_up(gport)), "the site's helper listens on {gport}");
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
/// the test can put a helper of its choosing on the port.
fn drop_daemons_helper(gport: u16) {
    pr::kill_all_live_children();
    assert!(wait_until(5000, || !port_up(gport)), "the daemon's helper let go of {gport}");
}

/// A helper as a daemon starts one for workspace `ws`'s site (service
/// `id`, with the row's frame policy), from `exe`.
fn spawn_helper(exe: &std::path::Path, gport: u16, dport: u16, ws: Option<&str>, id: &str) -> Child {
    let stored = ws.map(|w| row(w).frame_ancestors).unwrap_or_default();
    let frame = k2_core::frame_policy::FramePolicy::from_stored(&stored).expect("frame policy");
    let args = k2_daemon::skin_gateway::helper_argv(gport, dport, None, &frame, id);
    let mut tries = 0;
    let child = loop {
        match Command::new(exe).args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            Ok(c) => break c,
            // A binary copied a moment ago: another thread's fork may still
            // hold its write handle (ETXTBSY) for an instant.
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 20 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => panic!("spawn helper {}: {e}", exe.display()),
        }
    };
    assert!(wait_until(8000, || port_up(gport)), "the helper listens on {gport}");
    child
}

/// Waits for `child` to end (it is this process's, so reap it).
fn ended(child: &mut Child) -> bool {
    wait_until(8000, || matches!(child.try_wait(), Ok(Some(_))))
}

fn helpers_of(id: &str) -> Vec<gateways::GatewayProc> {
    gateways::gateway_processes().into_iter().filter(|g| g.app.as_deref() == Some(id)).collect()
}

fn current_exe() -> PathBuf {
    pr::resolve_skin_gateway_exe().expect("the daemon binary")
}

/// The field case: the site's recorded helper runs a binary an update has
/// replaced. The start stops it and runs the site from this binary, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_helper_on_an_old_binary_is_replaced_at_the_start() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);

        // An older daemon's helper: its own copy of the binary, which the
        // update then removed (Linux shows the image as deleted; a Mac
        // names the old path, which is kept there so the kernel can).
        let old_dir = home.join("old-release");
        std::fs::create_dir_all(&old_dir).expect("old dir");
        let old_exe = old_dir.join("k2-daemon");
        std::fs::copy(current_exe(), &old_exe).expect("copy the binary");
        let mut old = spawn_helper(&old_exe, gport, dport, Some(&ws), &id);
        let old_pid = old.id() as i64;
        #[cfg(target_os = "linux")]
        std::fs::remove_file(&old_exe).expect("the update replaces it");
        set_row_pid(&ws, Some(old_pid));
        assert!(
            matches!(gateways::exe_state(old_pid as i32, &current_exe()), gateways::ExeState::Other(_)),
            "the stand-in runs another binary: {:?}",
            gateways::exe_state(old_pid as i32, &current_exe())
        );

        pr::boot_desired_running();

        assert!(ended(&mut old), "the old binary's helper was stopped");
        let r = row(&ws);
        let new_pid = r.pid.expect("the site runs again");
        assert_ne!(new_pid, old_pid, "a new helper");
        assert_eq!(r.error, None, "no bind clash: {:?}", r.error);
        assert!(wait_until(8000, || port_up(gport)), "the site answers on {gport}");
        let (status, body) = http(gport, "GET", "/login", None);
        assert_eq!(status, 200, "the App's web answers: {body}");
        let now = helpers_of(&id);
        assert_eq!(now.len(), 1, "one helper for the site: {now:?}");
        assert_eq!(i64::from(now[0].pid), new_pid);
        assert_eq!(gateways::exe_state(now[0].pid, &current_exe()), gateways::ExeState::Current);
        assert_eq!(now[0].upstream_port, Some(dport));
        drop(daemon);
    });
}

/// A helper on the site's port that isn't its recorded one (the row's pid
/// is gone) was a "bind clash" that left the orphan serving. Now it is
/// replaced. A helper of a stopped site is stopped. Another daemon's
/// helper (its `--app` isn't here) is left alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn orphans_and_stopped_sites_helpers_go_and_another_daemons_stays() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let exe = current_exe();

        // Orphan on a running site's port.
        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);
        let mut orphan = spawn_helper(&exe, gport, dport, Some(&ws), &id);
        set_row_pid(&ws, None);

        // A stopped site whose helper still runs.
        let sport = k2_core::test_env::loopback_test_port();
        let (sws, sid) = publish_site(dport, home, sport);
        drop_daemons_helper(sport);
        let mut stale = spawn_helper(&exe, sport, dport, Some(&sws), &sid);
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            ps::set_desired(&conn, &sws, NAME, DESIRED_STOPPED).expect("stop the site");
        }
        set_row_pid(&sws, Some(i64::from(stale.id())));

        // Another daemon's helper.
        let fport = k2_core::test_env::loopback_test_port();
        let foreign_id = uuid::Uuid::new_v4().to_string();
        let mut foreign = spawn_helper(&exe, fport, dport, None, &foreign_id);

        pr::boot_desired_running();

        assert!(ended(&mut orphan), "the orphan was stopped");
        let r = row(&ws);
        assert_eq!(r.error, None, "no bind clash: {:?}", r.error);
        let new_pid = r.pid.expect("the site runs again");
        assert!(wait_until(8000, || port_up(gport)), "the site answers");
        assert_eq!(http(gport, "GET", "/login", None).0, 200);
        let now = helpers_of(&id);
        assert_eq!(now.len(), 1, "{now:?}");
        assert_eq!(i64::from(now[0].pid), new_pid);

        assert!(ended(&mut stale), "the stopped site's helper was stopped");
        assert!(!port_up(sport), "nothing serves the stopped site");
        assert_eq!(row(&sws).desired, DESIRED_STOPPED, "the site stays stopped");

        assert!(matches!(foreign.try_wait(), Ok(None)), "another daemon's helper is left running");
        assert!(port_up(fport));
        let _ = foreign.kill();
        let _ = foreign.wait();
        drop(daemon);
    });
}

/// The site's own helper from this binary is kept by the start (guests
/// stay signed in across a restart); a quit stops it, the row still wants
/// it running, and the next start brings it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_keeps_the_helper_and_a_quit_stops_it() {
    let _g = lock();
    with_temp_home(|home| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let dport = daemon.port;
        let gport = k2_core::test_env::loopback_test_port();
        let (ws, id) = publish_site(dport, home, gport);
        drop_daemons_helper(gport);
        // As a restart finds it: this binary's helper, recorded, not held.
        let mut kept = spawn_helper(&current_exe(), gport, dport, Some(&ws), &id);
        let kept_pid = i64::from(kept.id());
        set_row_pid(&ws, Some(kept_pid));

        pr::boot_desired_running();
        assert_eq!(row(&ws).pid, Some(kept_pid), "the same helper");
        assert!(matches!(kept.try_wait(), Ok(None)), "kept running");
        assert_eq!(helpers_of(&id).len(), 1);

        assert!(gateways::has_live_skin_helpers(), "the start re-adopted it");
        let n = gateways::stop_skin_helpers_on_quit();
        assert_eq!(n, 1, "one helper stopped");
        assert!(ended(&mut kept), "a quit stops it");
        assert!(wait_until(5000, || !port_up(gport)));
        assert_eq!(row(&ws).desired, DESIRED_RUNNING, "the site still wants to run");
        assert!(helpers_of(&id).is_empty());

        pr::boot_desired_running();
        assert!(wait_until(8000, || port_up(gport)), "the next start runs it again");
        assert_eq!(http(gport, "GET", "/login", None).0, 200);
        assert_eq!(helpers_of(&id).len(), 1);
        drop(daemon);
    });
}
