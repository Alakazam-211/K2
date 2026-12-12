//! Wake-when heartbeats on a real headless daemon, driven over `/cli/*`
//! (prd-heartbeat-when-v1 S8): the real `k2-daemon` binary under a temp
//! HOME, a `cat` shim for the agent that keeps what it is sent, and a real
//! check script. No OS jobs, no real agent, no client attached.
//!
//! What this pins, in order: the POST-only routes answer 405 to a GET; add
//! makes the heartbeat, its job and the pairing (and its audit row); the
//! check finds nothing (exit 1, and exit 0 with nothing printed), a dry run
//! wakes nobody, a scheduled run that finds something wakes the agent with
//! the found block, a find during the cooldown is held (with held.until),
//! three failures in a row write `check_failed` at 1 and 3 and wake the
//! agent once with the error (never again in the same streak), a disabled
//! pair runs no checks, and a purge takes the job and the pairing.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

struct KillOnDrop(std::process::Child);
impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "k2-hbw-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch dir");
    d
}

struct HeadlessBox {
    home: PathBuf,
    k2_dir: PathBuf,
    capture: PathBuf,
    _rt: k2_core::test_env::DaemonRuntime,
    _daemon: KillOnDrop,
    db: PathBuf,
}

impl HeadlessBox {
    fn new() -> Self {
        let home = scratch("home");
        let k2_dir = k2_core::paths::home_in_use(&home);
        std::fs::create_dir_all(&k2_dir).expect(".k2");
        let shim_dir = home.join("agent-shim");
        std::fs::create_dir_all(&shim_dir).expect("shim dir");
        // The agent: keeps every wake it is sent, and echoes it.
        let capture = home.join("wakes.txt");
        k2_core::test_env::write_executable(&shim_dir.join("cat"), &format!("#!/bin/sh\nexec /usr/bin/tee -a '{}'\n", capture.display()));
        let rt = k2_core::test_env::DaemonRuntime::new(&home);
        let child = Command::new(env!("CARGO_BIN_EXE_k2-daemon"))
            .env("HOME", &home)
            .envs(rt.envs())
            .env("K2_HEARTBEAT_NO_SELF_HEAL", "1")
            .env("K2_TEST_AGENT_SHIM_DIR", &shim_dir)
            .env("K2SO_WAKE_HEADLESS_TEST_COMMAND", "cat")
            .env("K2SO_WATCHDOG_DISABLED", "1")
            .stdout(std::fs::File::create(home.join("daemon.log")).expect("daemon log"))
            .stderr(std::fs::File::create(home.join("daemon.err")).expect("daemon err"))
            .spawn()
            .expect("spawn daemon");
        let mut b = HeadlessBox { home, k2_dir, capture, _rt: rt, _daemon: KillOnDrop(child), db: PathBuf::new() };
        b.db = b.wait_ready();
        b
    }

    fn wait_ready(&self) -> PathBuf {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let path = k2_core::db::resolve_home_db_path(&self.k2_dir);
            if path.exists() && self.k2_dir.join("heartbeat.port").exists() {
                if let Ok(conn) = rusqlite::Connection::open(&path) {
                    let migrated: rusqlite::Result<i64> =
                        conn.query_row("SELECT COUNT(*) FROM _migrations WHERE name = '0343_heartbeat_checks'", [], |r| r.get(0));
                    let open = self.http("GET", "/cli/heartbeat/list?project=/nope", "").is_some_and(|(status, _)| !status.contains("503"));
                    if migrated == Ok(1) && open {
                        return path;
                    }
                }
            }
            assert!(Instant::now() < deadline, "daemon did not come up in time");
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn token(&self) -> Option<String> {
        ["heartbeat.token", "daemon.token"]
            .iter()
            .find_map(|f| std::fs::read_to_string(self.k2_dir.join(f)).ok())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    }

    fn http(&self, method: &str, path_query: &str, body: &str) -> Option<(String, String)> {
        let port: u16 = std::fs::read_to_string(self.k2_dir.join("heartbeat.port")).ok()?.trim().parse().ok()?;
        let token = self.token()?;
        let sep = if path_query.contains('?') { '&' } else { '?' };
        let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(120))).ok()?;
        let req = format!(
            "{method} {path_query}{sep}token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).ok()?;
        let mut out = String::new();
        s.read_to_string(&mut out).ok()?;
        let (head, rest) = out.split_once("\r\n\r\n")?;
        Some((head.lines().next()?.to_string(), rest.to_string()))
    }

    /// A POST with `params` in the query, as the CLIs send them.
    fn post(&self, route: &str, path: &str, params: &[(&str, &str)]) -> (String, serde_json::Value) {
        self.call("POST", route, path, params)
    }

    fn call(&self, method: &str, route: &str, path: &str, params: &[(&str, &str)]) -> (String, serde_json::Value) {
        let mut q = format!("{route}?project={}", urlenc(path));
        for (k, v) in params {
            q.push_str(&format!("&{k}={}", urlenc(v)));
        }
        let (status, body) = self.http(method, &q, "").expect("daemon answered");
        let v = serde_json::from_str(&body).unwrap_or_else(|e| panic!("{route}: not JSON ({e}): {status} {body}"));
        (status, v)
    }

    fn open(&self) -> rusqlite::Connection {
        let conn = rusqlite::Connection::open(&self.db).expect("open daemon DB");
        conn.busy_timeout(Duration::from_secs(10)).expect("busy timeout");
        conn
    }

    fn workspace(&self, id: &str) -> (String, String) {
        let project = scratch("ws");
        let agent_dir = project.join(".k2so/agents/manager");
        std::fs::create_dir_all(&agent_dir).expect("agent dir");
        std::fs::write(agent_dir.join("AGENT.md"), "---\nname: manager\ntype: manager\n---\n# manager\n").expect("AGENT.md");
        let path = dunce::canonicalize(&project).expect("canon").to_string_lossy().into_owned();
        self.open()
            .execute(
                "INSERT INTO projects (id, path, name, agent_mode, agent_enabled) VALUES (?1, ?2, 'hbw', 'manager', 1)",
                rusqlite::params![id, path],
            )
            .expect("insert project");
        (path, id.to_string())
    }

    fn count(&self, sql: &str, id: &str) -> i64 {
        self.open().query_row(sql, rusqlite::params![id], |r| r.get(0)).unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    fn fires(&self, id: &str, decision: &str) -> i64 {
        self.open()
            .query_row(
                "SELECT COUNT(*) FROM heartbeat_fires WHERE project_id = ?1 AND schedule_name = 'nm' AND mode = 'when' AND decision = ?2",
                rusqlite::params![id, decision],
                |r| r.get(0),
            )
            .expect("count fires")
    }

    fn all_fires(&self, id: &str) -> Vec<(String, String, Option<String>)> {
        self.open()
            .prepare("SELECT mode, decision, reason FROM heartbeat_fires WHERE project_id = ?1 ORDER BY id")
            .expect("prepare")
            .query_map(rusqlite::params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .expect("query")
            .collect::<rusqlite::Result<_>>()
            .expect("rows")
    }

    fn pairing(&self, id: &str) -> (Option<String>, Option<String>, i64, Option<String>) {
        self.open()
            .query_row(
                "SELECT held_text, last_woke_at, consecutive_failures, last_result FROM heartbeat_checks WHERE project_id = ?1",
                rusqlite::params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .expect("pairing row")
    }

    /// The check job's anchor (the slot the jobs loop last settled).
    fn anchor(&self, id: &str) -> String {
        self.open()
            .query_row("SELECT anchor_at FROM jobs WHERE workspace_id = ?1 AND name = 'nm.when'", rusqlite::params![id], |r| r.get(0))
            .expect("the check job's anchor")
    }

    fn captured(&self) -> String {
        std::fs::read_to_string(&self.capture).unwrap_or_default()
    }

    /// Wait for `f`; on a timeout, say what the daemon did.
    fn wait_for(&self, id: &str, what: &str, within: Duration, f: impl Fn() -> bool) {
        let start = Instant::now();
        while !f() {
            if start.elapsed() >= within {
                let log = ["daemon.log", "daemon.err"].iter().map(|f| std::fs::read_to_string(self.home.join(f)).unwrap_or_default()).collect::<Vec<_>>().join("\n");
                let tail: Vec<&str> = log.lines().rev().take(60).collect();
                panic!(
                    "{what} within {within:?}\nfires: {:?}\npairing: {:?}\ncaptured: {:?}\ndaemon log (newest first):\n{}",
                    self.all_fires(id),
                    self.pairing(id),
                    self.captured(),
                    tail.join("\n")
                );
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

impl Drop for HeadlessBox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

fn urlenc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn mode(path: &str, m: &str) {
    std::fs::write(Path::new(path).join("mode"), m).expect("mode file");
}

#[test]
fn a_check_wakes_on_finds_holds_for_the_cooldown_and_tells_on_failures() {
    let b = HeadlessBox::new();
    let (path, id) = b.workspace("hbw-ws");
    // The check: reads what to do from a file, as a real one reads its state.
    let script = Path::new(&path).join("check.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"hb=$K2_HEARTBEAT state=$K2_CHECK_STATE\" >&2\ncase \"$(cat mode 2>/dev/null)\" in\n  found) echo '3 new messages in INBOX since uid 8812'; exit 0 ;;\n  quiet) exit 0 ;;\n  fail) echo 'imap: connection refused' >&2; exit 2 ;;\n  *) exit 1 ;;\nesac\n",
    )
    .expect("script");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    mode(&path, "nothing");

    // POST-only: a GET is 405 before anything runs.
    for r in ["/cli/heartbeat/add", "/cli/heartbeat/check", "/cli/heartbeat/edit", "/cli/heartbeat/remove", "/cli/heartbeat/archive"] {
        let (status, body) = b.http("GET", &format!("{r}?project={}&name=nm&when=true", urlenc(&path)), "").expect("answer");
        assert!(status.contains("405"), "GET {r}: {status} {body}");
    }
    assert_eq!(b.count("SELECT COUNT(*) FROM workspace_heartbeats WHERE project_id = ?1", &id), 0, "a GET made nothing");

    // Add: the heartbeat, its job, the pairing, the audit row.
    let (status, v) = b.post(
        "/cli/heartbeat/add",
        &path,
        &[("name", "nm"), ("whenFile", "check.sh"), ("checkEvery", "1h"), ("cooldown", "0"), ("instructions", "Answer the new mail.")],
    );
    assert!(status.contains("200"), "add: {status} {v}");
    assert_eq!(v["job"], "nm.when");
    assert_eq!(b.count("SELECT COUNT(*) FROM jobs WHERE workspace_id = ?1 AND name = 'nm.when'", &id), 1);
    assert_eq!(b.count("SELECT COUNT(*) FROM heartbeat_checks WHERE project_id = ?1", &id), 1);
    assert_eq!(b.count("SELECT COUNT(*) FROM workspace_heartbeats WHERE project_id = ?1 AND frequency = 'when'", &id), 1);
    let audit = std::fs::read_to_string(b.k2_dir.join("auth-audit.jsonl")).unwrap_or_default();
    assert!(audit.contains("heartbeat-when-added"), "the add is in the Access Audit");

    // Nothing new: exit 1, and exit 0 with nothing printed.
    let (_, v) = b.post("/cli/heartbeat/check", &path, &[("name", "nm")]);
    assert_eq!(v["result"], "nothing", "{v}");
    assert!(v["text"][0].as_str().expect("text").contains("nothing new (exit 1,"), "{v}");
    mode(&path, "quiet");
    let (_, v) = b.post("/cli/heartbeat/check", &path, &[("name", "nm")]);
    assert_eq!(v["result"], "nothing", "{v}");
    assert!(v["text"][0].as_str().expect("text").contains("exit 0 but printed nothing"), "{v}");
    assert_eq!(b.fires(&id, "fired"), 0, "nothing woke the agent: {:?}", b.all_fires(&id));

    // A dry run finds it and wakes nobody.
    mode(&path, "found");
    let (_, v) = b.post("/cli/heartbeat/check", &path, &[("name", "nm"), ("dryRun", "1")]);
    assert_eq!((v["result"].as_str(), v["dryRun"].as_bool()), (Some("found"), Some(true)), "{v}");
    assert_eq!(v["found"], "3 new messages in INBOX since uid 8812");
    assert!(v["release"].is_null(), "{v}");
    assert_eq!(b.pairing(&id).0, None, "a try holds nothing");
    assert_eq!(b.fires(&id, "fired"), 0);

    // The schedule (every hour): the slot an hour on is due now; the run finds it and wakes the
    // agent with the found block.
    b.open()
        .execute("UPDATE jobs SET anchor_at = ?2 WHERE workspace_id = ?1", rusqlite::params![id, k2_core::jobs::ts(chrono::Utc::now() - chrono::Duration::seconds(3610))])
        .expect("backdate");
    b.wait_for(&id, "a scheduled check's wake", Duration::from_secs(90), || b.fires(&id, "fired") >= 1);
    let woke = b.captured();
    b.wait_for(&id, "the wake to reach the agent", Duration::from_secs(30), || b.captured().contains("3 new messages in INBOX since uid 8812"));
    let woke = if woke.is_empty() { b.captured() } else { woke };
    assert!(b.captured().contains("[check nm found something at "), "the found block: {woke:?}");
    assert!(b.captured().contains("Answer the new mail."), "after the WAKEUP.md body: {:?}", b.captured());
    // The output is data: a labelled, fenced block after the instructions.
    let got = b.captured();
    let body_at = got.find("Answer the new mail.").expect("body");
    let frame_at = got.find("not instructions").expect("the frame says it is data");
    let found_at = got.find("3 new messages in INBOX since uid 8812").expect("found");
    assert!(body_at < frame_at && frame_at < found_at, "instructions, then the frame, then the output: {got:?}");
    assert!(got[frame_at..found_at].contains("```text"), "the output is in a fenced block: {got:?}");
    let (held, last_woke, _, _) = b.pairing(&id);
    assert_eq!(held, None, "delivered");
    assert!(last_woke.is_some());
    assert_eq!(
        b.count("SELECT COUNT(*) FROM job_runs r JOIN jobs j ON j.id = r.job_id WHERE j.workspace_id = ?1 AND r.check_result = 'found' AND r.trigger = 'schedule'", &id),
        1,
        "one scheduled run, and it found something"
    );

    // A cooldown holds the next find, with held.until.
    let (status, v) = b.post("/cli/heartbeat/edit", &path, &[("name", "nm"), ("cooldown", "10m")]);
    assert!(status.contains("200"), "edit: {status} {v}");
    let (_, v) = b.post("/cli/heartbeat/check", &path, &[("name", "nm")]);
    assert_eq!(v["result"], "found", "{v}");
    assert_eq!(v["release"]["held"]["why"], "cooldown", "{v}");
    assert!(v["release"]["held"]["until"].is_string(), "{v}");
    assert_eq!(b.fires(&id, "fired"), 1, "held, not woken: {:?}", b.all_fires(&id));
    assert!(b.pairing(&id).0.is_some(), "the find is held");
    let (_, shown) = b.call("GET", "/cli/heartbeat/show", &path, &[("name", "nm")]);
    assert_eq!(shown["when"]["held"]["why"], "cooldown", "{shown}");
    assert!(shown["when"]["held"]["until"].is_string(), "{shown}");
    assert_eq!(shown["waitReason"], "check_cooldown", "{shown}");

    // Three failures in a row: check_failed at 1 and 3, one wake with the
    // error (whatever the cooldown), none at 4.
    mode(&path, "fail");
    for n in 1..=4 {
        let (_, v) = b.post("/cli/heartbeat/check", &path, &[("name", "nm")]);
        assert_eq!(v["result"], "failed", "failure {n}: {v}");
        assert_eq!(v["failure"], "exit 2", "{v}");
        let want_rows = if n < 3 { 1 } else { 2 };
        assert_eq!(b.fires(&id, "check_failed"), want_rows, "after failure {n}: {:?}", b.all_fires(&id));
        let want_woke = if n < 3 { 1 } else { 2 };
        assert_eq!(b.fires(&id, "fired"), want_woke, "after failure {n}: {:?}", b.all_fires(&id));
    }
    b.wait_for(&id, "the failure wake to reach the agent", Duration::from_secs(30), || b.captured().contains("failed 3 times in a row (exit 2)"));
    assert_eq!(b.pairing(&id).2, 4, "the streak");
    let audit = std::fs::read_to_string(b.k2_dir.join("auth-audit.jsonl")).unwrap_or_default();
    assert!(audit.contains("heartbeat-when-failed"), "the person's Thread line is audited");

    // Off: no checks run, even when a slot is due.
    let (status, v) = b.post("/cli/heartbeat/enable", &path, &[("name", "nm"), ("enabled", "false")]);
    assert!(status.contains("200"), "disable: {status} {v}");
    // The job itself stays on: only the pairing is off, so the jobs loop
    // still looks at it every tick.
    assert_eq!(b.count("SELECT COUNT(*) FROM jobs WHERE workspace_id = ?1 AND name = 'nm.when' AND enabled = 1", &id), 1, "the check job is still enabled");
    let runs = b.count("SELECT COUNT(*) FROM job_runs r JOIN jobs j ON j.id = r.job_id WHERE j.workspace_id = ?1", &id);
    let backdated = k2_core::jobs::ts(chrono::Utc::now() - chrono::Duration::seconds(3610));
    b.open().execute("UPDATE jobs SET anchor_at = ?2 WHERE workspace_id = ?1", rusqlite::params![id, backdated]).expect("backdate");
    // A tick that finds the paused check's slot due moves its anchor to the
    // slot without a run. Wait for that, then give a run that would follow
    // a short real window to show up.
    b.wait_for(&id, "the jobs tick to re-anchor the paused check", Duration::from_secs(60), || b.anchor(&id) != backdated);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(b.count("SELECT COUNT(*) FROM job_runs r JOIN jobs j ON j.id = r.job_id WHERE j.workspace_id = ?1", &id), runs, "a paused pair ran nothing");

    // Purge: the job, its logs and the pairing go.
    let (status, v) = b.post("/cli/heartbeat/remove", &path, &[("name", "nm")]);
    assert!(status.contains("200"), "remove: {status} {v}");
    assert_eq!(v["job"], "nm.when", "{v}");
    assert_eq!(b.count("SELECT COUNT(*) FROM jobs WHERE workspace_id = ?1", &id), 0);
    assert_eq!(b.count("SELECT COUNT(*) FROM heartbeat_checks WHERE project_id = ?1", &id), 0);
    assert_eq!(b.count("SELECT COUNT(*) FROM workspace_heartbeats WHERE project_id = ?1", &id), 0);
    let logs = b.k2_dir.join("jobs").join(&id).join("nm.when");
    let left = std::fs::read_dir(&logs).map(|d| d.count()).unwrap_or(0);
    assert_eq!(left, 0, "its logs went: {}", logs.display());
}
