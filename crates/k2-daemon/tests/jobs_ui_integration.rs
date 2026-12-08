//! The Jobs UI's data (prd-heartbeat-when-v1 S6, 0.46.19), end to end
//! through the REAL dispatcher (`k2_daemon::test_harness::start`), headless:
//!
//!   1. A Member login reads `list` (one workspace and `all=1`), `show`
//!      (with `runs=`) and `logs`, sees `canManage: false`, and every write
//!      route refuses it (403 `forbidden`); a GET on a write route is a 405.
//!   2. An Admin login stops a run: the run says `stoppedBy`. A skipped slot
//!      says `slotAt`. `pause --all` shows `pausedBy` and `pausedAt`.
//!   3. `scheduleText` is on the job (and `schedule` stays raw).
//!   4. `jobs_changed` reaches the bus for a change, and five changes in a
//!      burst are two frames (one at once, one trailing).
//!
//! ISOLATION: `$HOME` (the DB, connect users) is process-wide: every test
//! serializes on `TEST_LOCK` and uses a fresh `TempHome`.

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use k2_daemon::session_events::SessionEvent;
use k2_daemon::test_harness;
use serde_json::{json, Value};

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

const OWNER_TOKEN: &str = "owner-token-jobs-ui-0f1e2d3c";

/// How long a request, and a run, may take before the test fails. Alone a
/// response takes milliseconds and the `sh -c echo` run about a second;
/// the 0.47.0 final run's loaded node (a full integration group on 4 CPUs)
/// took over 20 s for the run (the wait then). 60 s, as the login tests'
/// helpers (auth_routes_integration.rs): still a loud failure for a stuck
/// one, naming it and the time waited.
const WAIT: Duration = Duration::from_secs(60);

/// A response or a run slower than this is logged (`SLOW`), so a slow pass
/// shows how slow.
const SLOW: Duration = Duration::from_secs(5);

struct Resp {
    status: u16,
    body: String,
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    // The request as named in a failure: the method and path, never the
    // query (it carries the token).
    let what = format!("{method} {}", path_and_query.split('?').next().unwrap_or(path_and_query));
    let started = Instant::now();
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).unwrap_or_else(|e| panic!("{what}: connect to test daemon: {e}"));
    stream.set_read_timeout(Some(WAIT)).expect("set read timeout");
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None => format!("{method} {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"),
    };
    stream.write_all(req.as_bytes()).expect("write request");
    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(r) = parse(&raw) {
            if started.elapsed() > SLOW {
                eprintln!("SLOW {what}: {:?}", started.elapsed());
            }
            return r;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof) => break,
            Err(e) => panic!("{what}: no complete response after {:?} (read timeout {WAIT:?}, {} bytes read): {e:?}", started.elapsed(), raw.len()),
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("no status in {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Resp { status, body }
}

fn parse(raw: &[u8]) -> Option<Resp> {
    let text = String::from_utf8_lossy(raw);
    let (headers, body) = text.split_once("\r\n\r\n")?;
    let status = headers.lines().next()?.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    let len = headers
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))?;
    (body.len() >= len).then(|| Resp { status, body: body.to_string() })
}

fn json_of(r: &Resp) -> Value {
    serde_json::from_str(&r.body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {:?}", r.body))
}

fn block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// A login with `role` through the real routes; returns its session token.
fn login_as(port: u16, username: &str, role: &str) -> String {
    let pw = "pw-jobs-ui-12345678";
    let r = http(port, "POST", &format!("/cli/users/add?token={OWNER_TOKEN}"), Some(&json!({"username": username, "password": pw, "mustChangePassword": false}).to_string()));
    assert_eq!(r.status, 200, "users/add {username}: {}", r.body);
    if role != "member" {
        let r = http(port, "POST", &format!("/cli/users/set-role?token={OWNER_TOKEN}"), Some(&json!({"username": username, "role": role}).to_string()));
        assert_eq!(r.status, 200, "set-role {username}: {}", r.body);
    }
    let r = http(port, "POST", "/cli/auth/login", Some(&json!({"username": username, "password": pw}).to_string()));
    assert_eq!(r.status, 200, "login {username}: {}", r.body);
    json_of(&r)["token"].as_str().expect("login token").to_string()
}

/// A registered workspace folder; returns its project id.
fn workspace(home: &std::path::Path, handle: &str) -> String {
    let path = home.join("ws").join(handle);
    std::fs::create_dir_all(&path).expect("workspace folder");
    let path = dunce::canonicalize(&path).expect("canonical");
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute("INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)", rusqlite::params![id, handle, path.to_string_lossy()])
        .expect("seed project");
    id
}

fn post(port: u16, route: &str, token: &str, body: Value) -> Resp {
    http(port, "POST", &format!("/cli/jobs/{route}?token={token}"), Some(&body.to_string()))
}

fn get(port: u16, route: &str, token: &str, query: &str) -> Resp {
    http(port, "GET", &format!("/cli/jobs/{route}?token={token}&{query}"), None)
}

/// The job's newest run once it has ended (at most 20 s).
fn ended_run(port: u16, ws: &str, name: &str) -> Value {
    let started = Instant::now();
    loop {
        let v = json_of(&get(port, "show", OWNER_TOKEN, &format!("workspace={ws}&name={name}&runs=1")));
        let run = v["job"]["runs"][0].clone();
        if run["outcome"].as_str().is_some_and(|o| o != "running") {
            if started.elapsed() > SLOW {
                eprintln!("SLOW {name}'s run ended after {:?}", started.elapsed());
            }
            return run;
        }
        assert!(started.elapsed() < WAIT, "{name}'s run never ended in {:?}: {v}", started.elapsed());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn members_read_jobs_and_change_none() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = k2_core::test_env::TempHome::new();
    let d = block(test_harness::start(OWNER_TOKEN));
    let port = d.port;
    let ws = workspace(home.path(), "jobsws");

    // The owner adds two jobs: one prints, one waits to be stopped.
    let r = post(port, "add", OWNER_TOKEN, json!({"workspace": ws, "name": "echoer", "cron": "0 9 * * 1-5", "argv": ["sh", "-c", "echo hello-from-job"]}));
    assert_eq!(r.status, 200, "add: {}", r.body);
    let job = json_of(&r)["job"].clone();
    assert_eq!(job["scheduleText"], "Weekdays 9 AM", "{job}");
    assert_eq!(job["schedule"], "cron 0 9 * * 1-5", "the raw schedule stays: {job}");
    let r = post(port, "add", OWNER_TOKEN, json!({"workspace": ws, "name": "sleeper", "every": "15m", "argv": ["sh", "-c", "sleep 60"]}));
    assert_eq!(r.status, 200, "add: {}", r.body);
    assert_eq!(json_of(&r)["job"]["scheduleText"], "Every 15m");

    let r = post(port, "run", OWNER_TOKEN, json!({"workspace": ws, "name": "echoer"}));
    assert_eq!(r.status, 200, "run: {}", r.body);
    let ran = ended_run(port, &ws, "echoer");
    assert_eq!(ran["outcome"], "ok", "{ran}");
    assert_eq!(ran["stoppedBy"], Value::Null, "{ran}");

    // 2. An Admin stops a run: the run keeps who.
    let admin = login_as(port, "jobsadmin", "admin");
    let r = post(port, "run", &admin, json!({"workspace": ws, "name": "sleeper"}));
    assert_eq!(r.status, 200, "admin run: {}", r.body);
    let r = post(port, "kill", &admin, json!({"workspace": ws, "name": "sleeper"}));
    assert_eq!(r.status, 200, "admin kill: {}", r.body);
    let killed = ended_run(port, &ws, "sleeper");
    assert_eq!(killed["outcome"], "killed", "{killed}");
    assert_eq!(killed["stoppedBy"], "connect:jobsadmin", "{killed}");

    // A skipped slot says which slot.
    let sleeper_id = json_of(&get(port, "show", OWNER_TOKEN, &format!("workspace={ws}&name=sleeper")))["job"]["id"].as_str().expect("id").to_string();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let slot = chrono::Utc::now() - chrono::Duration::hours(13);
        k2_core::jobs::insert_skipped(&conn, "skip-1", &sleeper_id, "skipped_missed", "schedule", Some(slot), "daemon", chrono::Utc::now())
            .expect("a skipped slot");
    }

    // 1. A Member reads everything.
    let member = login_as(port, "jobsmember", "member");
    let r = get(port, "list", &member, &format!("workspace={ws}"));
    assert_eq!(r.status, 200, "member list: {}", r.body);
    let list = json_of(&r);
    assert_eq!((list["canManage"].as_bool(), list["canPauseAll"].as_bool()), (Some(false), Some(false)), "{list}");
    assert_eq!(list["jobs"].as_array().map(Vec::len), Some(2), "{list}");
    assert_eq!(list["pausedAt"], Value::Null, "{list}");
    let r = get(port, "list", &member, "all=1&runs=5");
    assert_eq!(r.status, 200, "member list all: {}", r.body);
    let all = json_of(&r);
    let sleeper = all["jobs"].as_array().expect("jobs").iter().find(|j| j["name"] == "sleeper").expect("sleeper listed").clone();
    let runs = sleeper["runs"].as_array().expect("list runs=").clone();
    assert_eq!(runs.len(), 2, "the kill and the skipped slot: {sleeper}");
    assert_eq!(runs[0]["outcome"], "skipped_missed");
    assert!(runs[0]["slotAt"].as_str().is_some_and(|s| s.ends_with('Z')), "{}", runs[0]);

    let r = get(port, "show", &member, &format!("workspace={ws}&name=echoer&runs=20"));
    assert_eq!(r.status, 200, "member show: {}", r.body);
    let show = json_of(&r);
    assert_eq!(show["canManage"], false, "{show}");
    assert_eq!(show["job"]["runs"].as_array().map(Vec::len), Some(1), "{show}");
    assert!(show["job"]["grants"].is_array(), "{show}");
    let r = get(port, "show", &member, &format!("workspace={ws}&name=echoer&runs=0"));
    assert_eq!((r.status, json_of(&r)["error"]["code"].as_str()), (400, Some("bad_runs")), "{}", r.body);

    let r = get(port, "logs", &member, &format!("workspace={ws}&name=echoer"));
    assert_eq!(r.status, 200, "member logs: {}", r.body);
    let logs = json_of(&r);
    assert!(logs["log"].as_str().is_some_and(|l| l.contains("hello-from-job")), "{logs}");
    assert_eq!((logs["truncated"].as_bool(), logs["capped"].as_bool()), (Some(false), Some(false)), "{logs}");

    // ... and changes nothing.
    let one = json!({"workspace": ws, "name": "echoer"});
    for (route, body) in [
        ("add", json!({"workspace": ws, "name": "new", "every": "15m", "argv": ["true"]})),
        ("edit", json!({"workspace": ws, "name": "echoer", "every": "1h"})),
        ("run", one.clone()),
        ("enable", one.clone()),
        ("disable", one.clone()),
        ("kill", one.clone()),
        ("remove", one.clone()),
        ("pause", json!({"all": true})),
        ("resume", json!({"all": true})),
        ("pause", one.clone()),
    ] {
        let r = post(port, route, &member, body);
        assert_eq!(r.status, 403, "member {route}: {}", r.body);
        // The route floor (Admin for writes) or the handler refuses it:
        // either way an error, and nothing changes (checked below).
        assert!(!json_of(&r)["error"].is_null(), "member {route}: {}", r.body);
        let r = http(port, "GET", &format!("/cli/jobs/{route}?token={OWNER_TOKEN}"), None);
        assert_eq!(r.status, 405, "GET {route} is a 405: {}", r.body);
    }
    let still = json_of(&get(port, "show", OWNER_TOKEN, &format!("workspace={ws}&name=echoer")));
    assert_eq!((still["job"]["enabled"].as_bool(), still["job"]["schedule"].as_str()), (Some(true), Some("cron 0 9 * * 1-5")), "{still}");

    // Pause all (people only): who and when.
    let r = post(port, "pause", &admin, json!({"all": true}));
    assert_eq!(r.status, 200, "admin pause all: {}", r.body);
    let paused = json_of(&get(port, "list", &member, "all=1"));
    assert_eq!(paused["paused"], true, "{paused}");
    assert_eq!(paused["pausedBy"], "connect:jobsadmin", "{paused}");
    assert!(paused["pausedAt"].as_str().is_some_and(|s| s.ends_with('Z')), "{paused}");
    let owner_view = json_of(&get(port, "list", OWNER_TOKEN, "all=1"));
    assert_eq!((owner_view["canManage"].as_bool(), owner_view["canPauseAll"].as_bool()), (Some(true), Some(true)), "{owner_view}");
    let r = post(port, "resume", OWNER_TOKEN, json!({"all": true}));
    assert_eq!(r.status, 200, "resume all: {}", r.body);
    drop(d);
}

/// `jobs_changed`: a change reaches the bus with the workspace's path and
/// id; five changes in a burst are one frame at once and one trailing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn jobs_changed_is_sent_and_coalesced() {
    let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let home = k2_core::test_env::TempHome::new();
    let d = block(test_harness::start(OWNER_TOKEN));
    let port = d.port;
    let ws = workspace(home.path(), "eventsws");
    let mut rx = k2_daemon::session_events::subscribe();
    let frames = |rx: &mut tokio::sync::broadcast::Receiver<SessionEvent>, for_ms: u64| -> Vec<(String, String)> {
        let end = Instant::now() + Duration::from_millis(for_ms);
        let mut out = vec![];
        while Instant::now() < end {
            match rx.try_recv() {
                Ok(SessionEvent::JobsChanged { workspace_path, project_id }) if project_id == ws => out.push((workspace_path, project_id)),
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => panic!("bus: {e:?}"),
            }
        }
        out
    };

    let r = post(port, "add", OWNER_TOKEN, json!({"workspace": ws, "name": "ev", "every": "1h", "argv": ["true"]}));
    assert_eq!(r.status, 200, "add: {}", r.body);
    let got = frames(&mut rx, 600);
    assert_eq!(got.len(), 1, "one frame for one change: {got:?}");
    let want_path = k2_daemon::vault::workspace_path(&ws).expect("path");
    assert_eq!(got[0].0, want_path, "the frame names the workspace's folder");

    // A burst of five, meant to land inside one window. On a loaded node
    // the five requests themselves can take longer than the window (the
    // 0.47.0 final run's red): then the burst spans several windows, and
    // the rule is the one the coalescer keeps everywhere, frames at least a
    // window apart, so at most one per window it spans plus the trailing one.
    let window = k2_daemon::jobs::events::JOBS_COALESCE;
    let burst = Instant::now();
    for on in [false, true, false, true, false] {
        let r = post(port, if on { "enable" } else { "disable" }, OWNER_TOKEN, json!({"workspace": ws, "name": "ev"}));
        assert_eq!(r.status, 200, "toggle: {}", r.body);
    }
    let took = burst.elapsed();
    let got = frames(&mut rx, 900);
    if took < window {
        assert_eq!(got.len(), 2, "five changes inside one window are one frame and one trailing: {got:?}");
    } else {
        eprintln!("SLOW the five toggles took {took:?}, over one {window:?} window");
        let most = (took.as_millis() / window.as_millis()) as usize + 2;
        assert!((2..=most.min(5)).contains(&got.len()), "five changes over {took:?}: one frame at once, the last change in a trailing one, at most one a window: {got:?}");
    }

    // Steward (0.46.19): a run that prints its output (and its command
    // line) sends frames with none of it.
    let sentinel = format!("jobs-ui-sentinel-{}", uuid::Uuid::new_v4().simple());
    let r = post(port, "add", OWNER_TOKEN, json!({"workspace": ws, "name": "loud", "every": "1h", "argv": ["sh", "-c", format!("echo {sentinel}")]}));
    assert_eq!(r.status, 200, "add: {}", r.body);
    let r = post(port, "run", OWNER_TOKEN, json!({"workspace": ws, "name": "loud"}));
    assert_eq!(r.status, 200, "run: {}", r.body);
    let end = Instant::now() + Duration::from_secs(3);
    let mut seen = 0;
    while Instant::now() < end {
        match rx.try_recv() {
            Ok(ev @ SessionEvent::JobsChanged { .. }) => {
                let text = serde_json::to_string(&ev).expect("json");
                assert!(!text.contains(&sentinel) && !text.contains("loud"), "a frame carried job text: {text}");
                seen += 1;
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
            Err(e) => panic!("bus: {e:?}"),
        }
    }
    assert!(seen >= 2, "the add and the run sent frames: {seen}");
    let ran = ended_run(port, &ws, "loud");
    assert_eq!(ran["outcome"], "ok", "{ran}");
    drop(d);
}
