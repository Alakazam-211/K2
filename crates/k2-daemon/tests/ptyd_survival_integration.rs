//! k2-ptyd T1 survival harness (PRD prd-k2-ptyd-v1 §12 "Daemon survival").
//!
//! The REAL daemon binary, headless (no client, no supervisor), with the
//! switch on (`K2_PTYD=1`), in a scratch HOME. A fake agent
//! (`k2-ptyd-test-agent survive`) prints `seq=<n>` lines, calls
//! `GET /cli/whoami` over its `K2_HOOK_SOCK` every second, records any
//! byte it receives on stdin and any SIGHUP.
//!
//! The daemon is restarted five times mid-output — SIGTERM with no stop
//! intent, `kill -9` (a crash), `POST /cli/daemon/restart`, SIGTERM again,
//! `kill -9` again — and after each one the test asserts (L3, L5):
//! - the SAME agent pid is alive and never got a SIGHUP;
//! - the session is registered again under its SessionId (its screen reads
//!   back through `/cli/terminal/read?id=`);
//! - no `seq` line is missing across the restart (replay from the ring);
//! - zero unsolicited bytes reached the agent's stdin (P75);
//! - the agent's hook token still works over its cell socket and over TCP
//!   (a 200 after the restart, no 401/403 ever, P31, P44);
//! - a passport revoked before the restarts stays revoked, and the store's
//!   records and epochs are unchanged.
//!
//! Then `POST /cli/daemon/stop` (L2, P52): the agent and ptyd are gone.
//!
//! Needs k2-ptyd and k2-ptyd-test-agent: `K2_PTYD_BIN` /
//! `K2_PTYD_TEST_AGENT`, else the test builds them (`cargo build -p k2-ptyd
//! --bins` into its own target dir). A failed build fails loudly.
//! Never touches the real `~/.k2`, the keychain, a running daemon or its
//! ptyd: everything lives under the scratch HOME and only pids this test
//! started are killed.
// k2-ptyd is Unix-only until its Windows port (0.47: ConPTY, named pipe, Job Objects).
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// This test (and so the daemon binary next to it, same cargo invocation)
/// was built with `K2_PTYD_EMBED`: the daemon must launch its embedded
/// k2-ptyd from `~/.k2/bin/ptyd/`, and the harness proves it.
const EMBEDDED: bool = option_env!("K2_PTYD_EMBED").is_some();

/// The harness inputs from the environment (`K2_PTYD_BIN`,
/// `K2_PTYD_TEST_AGENT`, `K2_PTYD_PRELAUNCH_BIN`), read ONCE before the
/// first `Harness::new` clears every `K2_*` variable of this process.
/// (Reading them after the clear silently fell back to the target dir —
/// found by the S7 compatibility run.)
fn input(env: &str) -> Option<PathBuf> {
    static INPUTS: std::sync::OnceLock<std::collections::HashMap<&'static str, PathBuf>> = std::sync::OnceLock::new();
    INPUTS
        .get_or_init(|| {
            ["K2_PTYD_BIN", "K2_PTYD_TEST_AGENT", "K2_PTYD_PRELAUNCH_BIN"]
                .into_iter()
                .filter_map(|k| std::env::var_os(k).filter(|v| !v.is_empty()).map(|v| (k, PathBuf::from(v))))
                .collect()
        })
        .get(env)
        .cloned()
}

/// `env`'s file (read before the clear), else built with
/// `cargo build -p k2-ptyd --bins`.
fn bin(env: &str, name: &str) -> PathBuf {
    let p = input(env).unwrap_or_else(|| k2_core::test_env::built_workspace_bin("k2-ptyd", name));
    assert!(p.is_file(), "{env}={} is not a file", p.display());
    p
}

/// The k2-ptyd that runs is the binary under test (`K2_PTYD_BIN`, the
/// embedded one, or the target dir's), by its own `start v<version>` log
/// line — so the compatibility run (P66) provably ran the old release's.
fn assert_ptyd_binary(k2: &Path) {
    let exe = match option_env!("K2_PTYD_EMBED") {
        Some(p) => PathBuf::from(p),
        None => bin("K2_PTYD_BIN", "k2-ptyd"),
    };
    let out = Command::new(&exe).arg("--version").output().expect("k2-ptyd --version");
    let v = k2_core::terminal::ptyd::client::parse_version_line(&String::from_utf8_lossy(&out.stdout))
        .unwrap_or_else(|| panic!("{} is not a k2-ptyd: {out:?}", exe.display()));
    let log = std::fs::read_to_string(k2.join("logs/ptyd.log")).unwrap_or_default();
    assert!(log.contains(&format!("start v{v} ")), "the k2-ptyd that ran is not {} (v{v}):\n{log}", exe.display());
}

fn alive(pid: i32) -> bool {
    // SAFETY: existence probe only.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    // kill(0) succeeded: the pid exists (same uid). Only rule out a zombie.
    // ps may show nothing for a live process: k2-ptyd and the daemon are
    // non-dumpable, so with /proc mounted hidepid=invisible (K2 compute's
    // job sandbox) their /proc entries are hidden from non-root.
    !is_zombie(pid)
}

/// macOS: libproc, not `ps` (setuid, so it can't run under a sandbox).
#[cfg(target_os = "macos")]
fn is_zombie(pid: i32) -> bool {
    match k2_core::mac_proc::bsd_info(pid) {
        Some(info) => info.zombie,
        None => {
            // Reaped since the kill(0) above. Anything else is a failed read.
            // SAFETY: existence probe only.
            assert_ne!(unsafe { libc::kill(pid, 0) }, 0, "libproc can't read live pid {pid}");
            true
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn is_zombie(pid: i32) -> bool {
    let out = Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().expect("ps");
    String::from_utf8_lossy(&out.stdout).trim_start().starts_with('Z')
}

/// macOS: libproc, not `ps` (setuid, so it can't run under a sandbox).
#[cfg(target_os = "macos")]
fn parent_pid(pid: i32) -> i32 {
    k2_core::mac_proc::bsd_info(pid).unwrap_or_else(|| panic!("ppid of {pid}: no bsd info")).ppid
}

#[cfg(not(target_os = "macos"))]
fn parent_pid(pid: i32) -> i32 {
    let out = Command::new("ps").args(["-o", "ppid=", "-p", &pid.to_string()]).output().expect("ps");
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap_or_else(|_| panic!("ppid of {pid}: {out:?}"))
}

fn wait_for<T>(what: &str, within: Duration, mut f: impl FnMut() -> Option<T>) -> T {
    let t = Instant::now();
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(t.elapsed() < within, "timed out after {within:?} waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One HTTP/1.1 request to the daemon; (status, body).
fn http(port: u16, method: &str, path: &str, body: &str) -> (u16, String) {
    let mut s = match TcpStream::connect(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(_) => return (0, String::new()),
    };
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    (status, body)
}

struct Harness {
    home: PathBuf,
    k2: PathBuf,
    daemon: Option<Child>,
    boots: usize,
    agent_pid: Option<i32>,
    ptyd_pid: Option<i32>,
    /// `K2_PTYD` for the daemon (`None`: unset, the default switch).
    ptyd_env: Option<&'static str>,
    /// Extra env for the next `start` (S7 test knobs).
    extra_env: Vec<(String, String)>,
}

impl Drop for Harness {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Fail loudly WITH the evidence: ptyd's log and the daemon logs.
            let tail = |p: PathBuf| {
                let s = std::fs::read_to_string(&p).unwrap_or_else(|e| format!("({e})"));
                let lines: Vec<&str> = s.lines().collect();
                let from = lines.len().saturating_sub(60);
                eprintln!("──── {} (last {} lines) ────\n{}", p.display(), lines.len() - from, lines[from..].join("\n"));
            };
            tail(self.k2.join("logs/ptyd.log"));
            for b in 1..=self.boots {
                tail(self.home.join(format!("daemon-{b}.log")));
            }
        }
        if let Some(c) = self.daemon.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
        for p in [self.agent_pid, self.ptyd_pid].into_iter().flatten() {
            // SAFETY: pids this test started (its agent, its ptyd).
            unsafe { libc::kill(p, libc::SIGKILL) };
        }
    }
}

impl Harness {
    fn new(tag: &str) -> Harness {
        let _ = input("K2_PTYD_BIN"); // capture the inputs before the clear
        for k in std::env::vars().map(|(k, _)| k).filter(|k| k.starts_with("K2_") || k.starts_with("K2SO_")).collect::<Vec<_>>() {
            std::env::remove_var(k);
        }
        // Short path: ptyd's control socket and the cell sockets live under it.
        let home = k2_core::test_env::short_tmp(format!("k2sv{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).unwrap();
        std::fs::create_dir_all(home.join("ws")).unwrap();
        std::fs::create_dir_all(home.join("xdg")).unwrap();
        std::fs::create_dir_all(home.join("tmp")).unwrap();
        let k2 = k2_core::paths::home_in_use(&home);
        Harness { home, k2, daemon: None, boots: 0, agent_pid: None, ptyd_pid: None, ptyd_env: Some("1"), extra_env: Vec::new() }
    }

    fn start(&mut self) -> u16 {
        self.boots += 1;
        let log = std::fs::File::create(self.home.join(format!("daemon-{}.log", self.boots))).unwrap();
        let agent = bin("K2_PTYD_TEST_AGENT", "k2-ptyd-test-agent");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_k2-daemon"));
        // A daemon built with K2_PTYD_EMBED (the release Linux and standalone
        // macOS daemons, P84) runs the k2-ptyd it carries: no K2_PTYD_BIN.
        if !EMBEDDED {
            cmd.env("K2_PTYD_BIN", bin("K2_PTYD_BIN", "k2-ptyd"));
        }
        match self.ptyd_env {
            Some(v) => cmd.env("K2_PTYD", v),
            None => cmd.env_remove("K2_PTYD"),
        };
        let child = cmd
            .env("HOME", &self.home)
            .env("XDG_RUNTIME_DIR", self.home.join("xdg"))
            .env("TMPDIR", self.home.join("tmp"))
            .envs(self.extra_env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .env("K2_TEST_AGENT_SHIM_DIR", agent.parent().unwrap())
            .env("K2_TUNNEL_LEASE", "off")
            .env("K2_CONNECT_BASE", "http://127.0.0.1:1")
            .env("K2_CERT_BROKER_URL", "http://127.0.0.1:1")
            .env("K2_HANDOFF_DROPIN", "off")
            .env("K2_HEARTBEAT_NO_SELF_HEAL", "1")
            .env("K2_LLM_ACCOUNTS_LOOP", "0")
            .env("K2SO_WATCHDOG_DISABLED", "1")
            .env_remove("INVOCATION_ID")
            .env_remove("NOTIFY_SOCKET")
            .env_remove("XPC_SERVICE_NAME")
            .env_remove("K2_AIRGAP")
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("spawn k2-daemon");
        self.daemon = Some(child);
        let port = wait_for("daemon.port", Duration::from_secs(30), || {
            std::fs::read_to_string(self.k2.join("daemon.port")).ok()?.trim().parse::<u16>().ok()
        });
        wait_for("/boot-status phase=ready", Duration::from_secs(60), || {
            if let Some(c) = self.daemon.as_mut() {
                if let Ok(Some(st)) = c.try_wait() {
                    panic!("daemon boot {} exited early: {st} (log {})", self.boots, self.home.join(format!("daemon-{}.log", self.boots)).display());
                }
            }
            let (s, b) = http(port, "GET", "/boot-status", "");
            (s == 200 && b.contains("\"ready\"")).then_some(())
        });
        if self.ptyd_pid.is_none() {
            self.ptyd_pid = std::fs::read_to_string(self.k2.join("run/ptyd/lock")).ok().and_then(|s| s.trim().parse().ok());
        }
        port
    }

    fn daemon_pid(&self) -> i32 {
        self.daemon.as_ref().expect("daemon").id() as i32
    }

    fn token(&self) -> String {
        std::fs::read_to_string(self.k2.join("daemon.token")).expect("daemon.token").trim().to_string()
    }

    fn wait_daemon_exit(&mut self, within: Duration) {
        let mut c = self.daemon.take().expect("daemon");
        let t = Instant::now();
        loop {
            if c.try_wait().expect("try_wait").is_some() {
                return;
            }
            if t.elapsed() > within {
                let _ = c.kill();
                let _ = c.wait();
                panic!("daemon did not exit within {within:?}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn seqs_of(lines: &[String]) -> Vec<u64> {
    let mut v = Vec::new();
    for l in lines {
        for tok in l.split_whitespace() {
            if let Some(n) = tok.strip_prefix("seq=").and_then(|n| n.parse().ok()) {
                v.push(n);
            }
        }
    }
    v
}

/// The session's screen + scrollback through the daemon (proves it is
/// registered under its SessionId).
fn read_screen(port: u16, token: &str, sid: &str) -> Vec<String> {
    let (s, body) = http(port, "GET", &format!("/cli/terminal/read?token={token}&id={sid}&lines=3000"), "");
    assert_eq!(s, 200, "terminal read of session {sid}: {body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_else(|e| panic!("terminal read body {body}: {e}"));
    v["lines"].as_array().expect("lines").iter().map(|l| l.as_str().unwrap_or_default().to_string()).collect()
}

/// `seq` numbers are consecutive in what the Term holds and reach past
/// `past`. Returns the highest.
fn assert_no_gap(port: u16, token: &str, sid: &str, past: u64, what: &str) -> u64 {
    let max = wait_for(&format!("seq past {past} after {what}"), Duration::from_secs(15), || {
        let seqs = seqs_of(&read_screen(port, token, sid));
        let max = *seqs.iter().max()?;
        (max > past + 5).then_some(max)
    });
    let seqs = seqs_of(&read_screen(port, token, sid));
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), seqs.len(), "{what}: a seq line appears twice (replay duplicated bytes)");
    let gaps: Vec<_> = sorted.windows(2).filter(|w| w[1] != w[0] + 1).map(|w| (w[0], w[1])).collect();
    assert!(gaps.is_empty(), "{what}: seq gaps {gaps:?} (bytes lost across the restart)");
    assert!(sorted.first().copied().unwrap_or(u64::MAX) <= past, "{what}: the Term lost the lines before the restart");
    max
}

fn hook_lines(dir: &Path) -> Vec<(u128, String)> {
    log_lines(dir, "hook.log")
}

/// `GET /cli/whoami` over TCP with `token` as a Bearer: (status, body).
fn bearer_whoami(port: u16, token: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(s, "GET /cli/whoami HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

/// `~/.k2/hook-sessions.json`.
fn hook_store(k2: &Path) -> serde_json::Value {
    let raw = std::fs::read_to_string(k2.join("hook-sessions.json")).expect("hook-sessions.json");
    serde_json::from_str(&raw).unwrap_or_else(|e| panic!("hook-sessions.json: {e}: {raw}"))
}

/// The agent's TCP (`K2_PORT`) calls: `<unix_ms> <status|ERR:…>`.
fn tcp_lines(dir: &Path) -> Vec<(u128, String)> {
    log_lines(dir, "tcp.log")
}

/// S5 (no refused window): every call the agent made — over its cell
/// socket and over TCP, including the ones started while no daemon ran —
/// got a real answer: no refused/failed connect, no migrating 503.
///
/// Counted from the agent's first served cell call on: a call made before
/// the daemon bound the cell socket at spawn (a race the CLI's exit-7
/// retry covers) is not a restart failure.
fn assert_no_failed_calls(dir: &Path, what: &str) {
    let since = hook_lines(dir).into_iter().find(|(_, r)| served(r)).map(|(t, _)| t).expect("a served cell call before any restart");
    for (file, lines) in [("hook.log", hook_lines(dir)), ("tcp.log", tcp_lines(dir))] {
        let failed: Vec<_> = lines.iter().filter(|(t, r)| *t >= since && (r.starts_with("ERR:") || r == "503")).collect();
        assert!(failed.is_empty(), "{what}: the agent's calls failed during a restart ({file}): {failed:?}");
    }
}

fn log_lines(dir: &Path, name: &str) -> Vec<(u128, String)> {
    std::fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (t, r) = l.split_once(' ')?;
            Some((t.parse().ok()?, r.to_string()))
        })
        .collect()
}

/// The cell server authenticated the agent's passport and ran the handler:
/// 200, or the handler's own 400 "cannot determine identity" (the scratch
/// workspace isn't a registered project). A refused token is 401/403; a
/// dead socket is `ERR:connect:…`.
fn served(r: &str) -> bool {
    r == "200" || r == "400"
}

/// The workspace the agent runs in (name = its Thread address).
const WS: &str = "survive";

/// Ask the agent to post `text` to its workspace's Thread with its own
/// passport over its cell socket; wait for a 2xx and for the text to read
/// back from the Thread.
fn agent_thread_post(port: u16, token: &str, dir: &Path, text: &str) {
    std::fs::write(dir.join("thread-req"), format!("{WS}\n{text}")).unwrap();
    let status = wait_for(&format!("the agent's Thread post {text}"), Duration::from_secs(15), || {
        let log = std::fs::read_to_string(dir.join("thread.log")).ok()?;
        log.lines().find_map(|l| l.strip_prefix(&format!("{text} ")).map(str::to_string))
    });
    assert!(status.starts_with('2'), "the agent's Thread post {text} returned {status}");
    wait_for(&format!("{text} in the Thread"), Duration::from_secs(10), || {
        let (s, b) = http(port, "GET", &format!("/cli/thread?token={token}&addr={WS}&limit=50"), "");
        (s == 200 && b.contains(text)).then_some(())
    });
}

/// The activity row of `sid` from `/cli/activity/snapshot` (searched
/// anywhere in the reply, so the test doesn't pin the envelope).
fn activity_row(port: u16, token: &str, sid: &str) -> serde_json::Value {
    fn find(v: &serde_json::Value, sid: &str) -> Option<serde_json::Value> {
        match v {
            serde_json::Value::Object(m) if m.get("sessionId").and_then(|s| s.as_str()) == Some(sid) => Some(v.clone()),
            serde_json::Value::Object(m) => m.values().find_map(|x| find(x, sid)),
            serde_json::Value::Array(a) => a.iter().find_map(|x| find(x, sid)),
            _ => None,
        }
    }
    let (s, b) = http(port, "GET", &format!("/cli/activity/snapshot?token={token}"), "");
    assert_eq!(s, 200, "activity snapshot: {b}");
    let v: serde_json::Value = serde_json::from_str(&b).unwrap_or_else(|e| panic!("activity snapshot JSON {e}: {b}"));
    find(&v, sid).unwrap_or_else(|| panic!("no activity row for session {sid}: {b}"))
}

fn now_ms() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()
}

#[derive(Debug, Clone, Copy)]
enum Restart {
    Sigterm,
    Kill9,
    Route,
}

#[test]
fn agents_survive_daemon_restarts_and_end_on_stop() {
    let mut h = Harness::new("");
    let port = h.start();
    let token = h.token();
    let dir = h.home.join("agent");
    // Folder name = workspace name = its handle (the Thread address).
    let ws = h.home.join(WS);
    std::fs::create_dir_all(&ws).unwrap();

    // A registered workspace with a file-delivered vault secret, so the
    // agent gets a passport bound to it, a Thread, and a secrets dir.
    let persona = k2_core::workspace::agent_identity::workspace_agent_md_path(&ws.to_string_lossy());
    std::fs::create_dir_all(persona.parent().expect("persona dir")).unwrap();
    std::fs::write(&persona, format!("---\nname: {WS}\n---\n# {WS}\n")).unwrap();
    let (s, b) = http(port, "POST", &format!("/cli/projects/create?token={token}"), &serde_json::json!({"name": WS, "path": ws.to_string_lossy()}).to_string());
    assert_eq!(s, 200, "projects/create: {b}");
    let project_id = serde_json::from_str::<serde_json::Value>(&b).unwrap()["id"].as_str().unwrap_or_else(|| panic!("project id in {b}")).to_string();
    // Its default agent is a custom preset (the fake agent): K2 owns such a
    // workspace's Thread id (GL44), so its Thread works with no model CLI.
    let preset = uuid::Uuid::new_v4().to_string();
    let (s, b) = http(port, "POST", &format!("/cli/presets/create?token={token}"), &serde_json::json!({"id": preset, "label": "survive-agent", "command": "k2-ptyd-test-agent"}).to_string());
    assert_eq!(s, 200, "presets/create: {b}");
    let (s, b) = http(port, "POST", &format!("/cli/projects/update?token={token}"), &serde_json::json!({"id": project_id, "defaultAgent": preset}).to_string());
    assert_eq!(s, 200, "projects/update: {b}");
    let secret = {
        use base64::Engine as _;
        serde_json::json!({"name": "SURVIVE_FILE", "kind": "generic", "scope": "workspace", "workspace": WS, "delivery": "file",
            "hosts": ["api.example.com"], "valueB64": base64::engine::general_purpose::STANDARD.encode("kept-across-restarts")})
    };
    let (s, b) = http(port, "POST", &format!("/cli/vault/set?token={token}"), &secret.to_string());
    assert_eq!(s, 200, "vault/set: {b}");

    // Spawn the fake agent like the renderer opens a tab.
    let body = serde_json::json!({
        "agent_name": "tab-survive",
        "cwd": ws.to_string_lossy(),
        "command": "k2-ptyd-test-agent",
        "args": ["survive", dir.to_string_lossy(), "50"],
        "cols": 100,
        "rows": 30,
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "v2 spawn: {resp}");
    let sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let pid: i32 = wait_for("agent pid file", Duration::from_secs(15), || std::fs::read_to_string(dir.join("pid")).ok()?.trim().parse().ok());
    h.agent_pid = Some(pid);
    let ptyd = h.ptyd_pid.expect("ptyd launched (the switch is on)");
    assert_ptyd_binary(&h.k2);
    if let Some(embedded) = option_env!("K2_PTYD_EMBED") {
        // P84: the daemon wrote the k2-ptyd it carries to its versioned path
        // (and runs that copy): byte-identical to what the build embedded.
        let want = std::fs::read(embedded).unwrap_or_else(|e| panic!("read {embedded}: {e}"));
        let copies: Vec<PathBuf> = std::fs::read_dir(h.k2.join("bin/ptyd"))
            .expect("~/.k2/bin/ptyd exists")
            .filter_map(|e| e.ok().map(|e| e.path().join("k2-ptyd")))
            .filter(|p| p.is_file())
            .collect();
        assert_eq!(copies.len(), 1, "one versioned k2-ptyd copy: {copies:?}");
        assert!(std::fs::read(&copies[0]).unwrap() == want, "the versioned copy is the embedded k2-ptyd");
        // ...and it came from the daemon's own bytes, not a k2-ptyd beside it.
        let log = std::fs::read_to_string(h.home.join("daemon-1.log")).unwrap_or_default();
        assert!(log.contains("[ptyd] k2-ptyd source: embedded in the daemon"), "the daemon did not use its embedded k2-ptyd");
    }
    assert_eq!(parent_pid(pid), ptyd, "the agent's parent is k2-ptyd, not the daemon");
    assert_ne!(ptyd, h.daemon_pid());
    wait_for("the agent's first served hook call", Duration::from_secs(15), || hook_lines(&dir).iter().any(|(_, r)| served(r)).then_some(()));
    let mut past = assert_no_gap(port, &token, &sid, 0, "spawn");
    let secrets = PathBuf::from(std::fs::read_to_string(dir.join("secrets_dir")).expect("secrets_dir record"));
    assert!(!secrets.as_os_str().is_empty(), "the agent got no K2_SECRETS_DIR");
    let secret_file = secrets.join("SURVIVE_FILE");
    assert_eq!(std::fs::read_to_string(&secret_file).expect("secret file at spawn"), "kept-across-restarts");
    agent_thread_post(port, &token, &dir, "before-restarts");

    // A second session, closed now: its passport stays revoked through every
    // restart below, on the epoch the store keeps.
    let closed_probe = h.home.join("closed-probe.json");
    let body = serde_json::json!({
        "agent_name": "tab-closed",
        "cwd": ws.to_string_lossy(),
        "command": "k2-ptyd-test-agent",
        "args": ["probe", closed_probe.to_string_lossy()],
        "cols": 100,
        "rows": 30,
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "spawn tab-closed: {resp}");
    let closed_sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let closed_env: serde_json::Value = wait_for("tab-closed's env probe", Duration::from_secs(15), || serde_json::from_str(&std::fs::read_to_string(&closed_probe).ok()?).ok());
    let closed_env_of = |k: &str| closed_env["env"].as_array().expect("env").iter().find(|p| p[0] == k).and_then(|p| p[1].as_str()).unwrap_or_else(|| panic!("tab-closed: no {k}")).to_string();
    let closed_token = closed_env_of("K2_HOOK_TOKEN");
    let closed_sock = PathBuf::from(closed_env_of("K2_HOOK_SOCK"));
    let (s, b) = bearer_whoami(port, &closed_token);
    assert_ne!(s, 403, "tab-closed's passport before the close: {b}");
    let (s, b) = http(port, "POST", &format!("/cli/sessions/v2/close?token={token}"), &serde_json::json!({"agent_name": "tab-closed", "force": true}).to_string());
    assert_eq!(s, 200, "close tab-closed: {b}");
    wait_for("tab-closed's passport to be revoked", Duration::from_secs(15), || (bearer_whoami(port, &closed_token).0 == 403).then_some(()));
    let kept_store = hook_store(&h.k2);
    assert_eq!(kept_store["session_epochs"][&closed_sid], 1, "a revoke leaves its epoch: {kept_store}");
    assert!(kept_store["records"][&closed_sid].is_null(), "a revoked session keeps no record: {kept_store}");
    assert!(kept_store["records"][&sid]["token_digest"].is_string(), "no record of the agent: {kept_store}");

    let mut port = port;
    // S5: calls the agent started between a daemon's exit and its
    // successor's ready (they must all have completed, see below).
    let mut calls_in_windows = 0usize;
    for (i, mode) in [Restart::Sigterm, Restart::Kill9, Restart::Route, Restart::Sigterm, Restart::Kill9].into_iter().enumerate() {
        let what = format!("restart {} ({mode:?})", i + 1);
        // P37: the row as the agent's last daemon saw it.
        let row_before = activity_row(port, &h.token(), &sid);
        let down_at = now_ms();
        match mode {
            // SAFETY: the daemon this test started.
            Restart::Sigterm => unsafe {
                libc::kill(h.daemon_pid(), libc::SIGTERM);
            },
            Restart::Kill9 => unsafe {
                libc::kill(h.daemon_pid(), libc::SIGKILL);
            },
            Restart::Route => {
                let (s, b) = http(port, "POST", &format!("/cli/daemon/restart?token={}", h.token()), "");
                assert_eq!(s, 200, "{what}: {b}");
            }
        }
        h.wait_daemon_exit(Duration::from_secs(20));
        assert!(alive(pid), "{what}: the agent died with the daemon");
        assert!(alive(ptyd), "{what}: ptyd died with the daemon");
        // The agent keeps writing, and keeps calling the daemon (S5), while
        // no daemon is attached.
        std::thread::sleep(Duration::from_millis(1500));
        port = h.start();
        let ready_at = now_ms();
        let token = h.token();
        assert!(alive(pid), "{what}: the agent is gone after the restart");
        assert_eq!(parent_pid(pid), ptyd, "{what}: still the same ptyd's child");
        assert!(!dir.join("sighup").exists(), "{what}: the agent got a SIGHUP");
        past = assert_no_gap(port, &token, &sid, past, &what);
        let stdin = std::fs::read(dir.join("stdin")).unwrap_or_default();
        assert!(stdin.is_empty(), "{what}: unsolicited bytes reached the agent: {stdin:?}");
        wait_for(&format!("{what}: a served hook call after ready"), Duration::from_secs(15), || {
            hook_lines(&dir).iter().any(|(t, r)| *t >= ready_at && served(r)).then_some(())
        });
        let refused: Vec<_> = hook_lines(&dir).into_iter().chain(tcp_lines(&dir)).filter(|(_, r)| r == "401" || r == "403").collect();
        assert!(refused.is_empty(), "{what}: the agent's passport was refused: {refused:?}");
        // The revoked one stays revoked, and the store kept every record.
        let (s, b) = bearer_whoami(port, &closed_token);
        assert_eq!(s, 403, "{what}: tab-closed's revoked passport: {b}");
        assert!(!closed_sock.exists(), "{what}: tab-closed's cell socket came back");
        let store = hook_store(&h.k2);
        assert_eq!(store["session_epochs"], kept_store["session_epochs"], "{what}: session_epochs changed");
        assert_eq!(store["records"], kept_store["records"], "{what}: passport records changed");
        assert_eq!(store["global_epoch"], kept_store["global_epoch"], "{what}: global_epoch changed");
        // S5: calls the agent started while no daemon was ready completed
        // once it was (they queued in the sockets ptyd held, and the new
        // daemon held them until ready), and none failed.
        wait_for(&format!("{what}: a TCP call after ready"), Duration::from_secs(30), || {
            tcp_lines(&dir).iter().any(|(t, _)| *t >= ready_at).then_some(())
        });
        assert_no_failed_calls(&dir, &what);
        let in_window = hook_lines(&dir).into_iter().chain(tcp_lines(&dir)).filter(|(t, _)| *t >= down_at && *t < ready_at).count();
        calls_in_windows += in_window;
        // The renderer's reattach (empty-command spawn under the same key)
        // finds the adopted session instead of spawning (P43).
        let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &serde_json::json!({"agent_name": "tab-survive", "cwd": ws.to_string_lossy()}).to_string());
        assert_eq!(s, 200, "{what}: reattach: {resp}");
        let v: serde_json::Value = serde_json::from_str(&resp).unwrap();
        assert_eq!(v["sessionId"], sid.as_str(), "{what}: reattach returned another session: {resp}");
        assert_eq!(v["reused"], true, "{what}: reattach spawned instead of reusing: {resp}");
        let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
        assert!(log.contains(&format!("adopted session={sid}")), "{what}: the boot log has no adoption line");
        // P36: the vault secrets dir survived (and wasn't swept by the
        // vault's first tick before B1).
        assert_eq!(
            std::fs::read_to_string(&secret_file).unwrap_or_else(|e| panic!("{what}: secret file gone: {e}")),
            "kept-across-restarts"
        );
        // P27: /boot-status says ptyd is on and this boot adopted 1 session.
        let (s, b) = http(port, "GET", &format!("/boot-status?token={token}"), "");
        assert_eq!(s, 200, "{what}: boot-status: {b}");
        let bs: serde_json::Value = serde_json::from_str(&b).unwrap_or_else(|e| panic!("{what}: boot-status JSON {e}: {b}"));
        assert_eq!(bs["ptyd"], "on", "{what}: {b}");
        assert_eq!(bs["adopted"], 1, "{what}: {b}");
        // DA2: the adopted session has an activity row. P37: a restart
        // that kept the agent (SIGTERM, the restart route) carried the row
        // across (same lead clock); a crash wrote nothing, so the row
        // starts fresh and unconfirmed.
        let row_after = activity_row(port, &token, &sid);
        match mode {
            Restart::Sigterm | Restart::Route => {
                assert!(log.contains(&format!("adopted session={sid}")) && log.contains("activity_row=carried"), "{what}: the row was not carried");
                assert_eq!(row_after["lead"], row_before["lead"], "{what}: the carried row lost its lead state");
                assert_eq!(row_after["rev"], row_before["rev"], "{what}: the carried row is not the saved one");
                assert!(!h.k2.join(format!("run/activity/{sid}.json")).exists(), "{what}: the carried row file was not consumed");
            }
            Restart::Kill9 => {
                assert!(log.contains("activity_row=fresh"), "{what}: a crash carried a row");
                assert_eq!(row_after["reason"], "unconfirmed", "{what}: {row_after}");
            }
        }
        // The agent's own Thread write (its passport) lands after the restart.
        agent_thread_post(port, &token, &dir, &format!("after-restart-{}", i + 1));
    }

    assert!(
        calls_in_windows >= 5,
        "S5: only {calls_in_windows} agent call(s) fell inside a restart window; the test did not exercise the refused window"
    );

    // P74 (V2): the adopted agent's ancestry is agent → ptyd → init, no
    // daemon pid. A child of it with every K2 variable stripped still
    // isn't a person to the vault socket: the one fixed refusal, its reason
    // only in the audit.
    std::fs::write(dir.join("vault-probe"), "").unwrap();
    let probe = wait_for("the vault person-check probe", Duration::from_secs(15), || {
        std::fs::read_to_string(dir.join("vault-probe.out")).ok().filter(|s| !s.is_empty())
    });
    assert!(
        probe.starts_with("HTTP/1.1 403 Forbidden") && probe.contains(r#"{"error":{"code":"forbidden","hint":"#) && probe.contains("open a terminal outside"),
        "P74: an env-stripped process under ptyd must not pass as a person: {probe}"
    );
    let audit = std::fs::read_to_string(h.home.join(".k2/auth-audit.jsonl")).unwrap_or_default();
    assert!(
        audit.lines().any(|l| l.contains("\"vault-sock\"") && l.contains("refused inside_k2")),
        "P74: the refusal is audited by category: {audit}"
    );

    // L2: an explicit stop ends the agent (and ptyd, which then holds nothing).
    let (s, b) = http(port, "POST", &format!("/cli/daemon/stop?token={}", h.token()), "");
    assert_eq!(s, 200, "stop: {b}");
    assert!(b.contains("\"stopping\":true"), "{b}");
    h.wait_daemon_exit(Duration::from_secs(20));
    wait_for("the agent to end after a stop", Duration::from_secs(10), || (!alive(pid)).then_some(()));
    wait_for("ptyd to exit after a stop", Duration::from_secs(10), || (!alive(ptyd)).then_some(()));
    assert!(!secrets.exists(), "a stop removes the ended session's secrets dir");
    h.agent_pid = None;
    h.ptyd_pid = None;
    let _ = std::fs::remove_dir_all(&h.home);
}

/// `ring=<start>..<end>` start from this boot's adoption line for `sid`.
fn adopted_ring_start(log: &str, sid: &str) -> u64 {
    let line = log
        .lines()
        .find(|l| l.contains(&format!("adopted session={sid} ")) && l.contains("ring="))
        .unwrap_or_else(|| panic!("no adoption line for {sid}"));
    let ring = line.split_whitespace().find_map(|w| w.strip_prefix("ring=")).expect("ring=");
    ring.split("..").next().and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("ring start in {line}"))
}

/// T2 for S4 (PRD §7.7, P41, P42, P78): the screen a restart hands over is
/// the screen that was there, even when the ring no longer holds it.
///
/// The agent prints `hist=0..99`, then repaints one line in place for
/// 6 MiB, so those lines fall out of ptyd's 4 MiB ring. A replay of the
/// ring alone can't bring them back; the screen saved at detach can.
/// 1. SIGTERM restart: adopted with `screen=restored`, the ring start is
///    past 0, and the whole screen + scrollback reads back identical.
/// 2. kill -9 restart: the saved screen is still valid (the agent is
///    idle), restored again, identical.
/// 3. Control: the saved screen is deleted before the next boot → the
///    session is `replayed` and the `hist=` lines are gone, which proves
///    steps 1–2 came from the snapshot.
/// 4. Stop: the session's saved screen is removed (S-5).
#[test]
fn the_screen_comes_back_whole_after_a_restart_even_past_the_ring() {
    let mut h = Harness::new("s4");
    let port = h.start();
    let token = h.token();
    let dir = h.home.join("tui");
    let ws = h.home.join("ws");
    let body = serde_json::json!({
        "agent_name": "tab-tui",
        "cwd": ws.to_string_lossy(),
        "command": "k2-ptyd-test-agent",
        "args": ["repaint", dir.to_string_lossy(), "6"],
        "cols": 100,
        "rows": 30,
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "v2 spawn: {resp}");
    let sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let pid: i32 = wait_for("tui agent pid", Duration::from_secs(15), || std::fs::read_to_string(dir.join("pid")).ok()?.trim().parse().ok());
    h.agent_pid = Some(pid);
    let ptyd = h.ptyd_pid.expect("ptyd launched");
    let before = wait_for("the repaint to finish", Duration::from_secs(60), || {
        let l = read_screen(port, &token, &sid);
        l.iter().any(|x| x.starts_with("repaint-done")).then_some(l)
    });
    let has_hist = |l: &[String]| (0..100).all(|i| l.iter().any(|x| x.trim_end() == format!("hist={i}")));
    assert!(has_hist(&before), "the live screen lost its scrollback before any restart");
    let snap = h.k2.join(format!("run/term/{sid}.snap"));

    for (step, kill) in [("SIGTERM", libc::SIGTERM), ("kill -9", libc::SIGKILL)] {
        // SAFETY: the daemon this test started.
        unsafe { libc::kill(h.daemon_pid(), kill) };
        h.wait_daemon_exit(Duration::from_secs(20));
        assert!(alive(pid) && alive(ptyd), "{step}: the agent or ptyd died");
        assert!(snap.is_file(), "{step}: no saved screen at {}", snap.display());
        let port = h.start();
        let token = h.token();
        let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
        assert!(log.contains(&format!("adopted session={sid} ")) && log.contains("screen=restored"), "{step}: the screen was not restored");
        assert!(adopted_ring_start(&log, &sid) > 0, "{step}: the ring never wrapped; the test proves nothing");
        let after = read_screen(port, &token, &sid);
        assert_eq!(after, before, "{step}: the restored screen differs from the one before the restart");
    }

    // 3. Control: without the saved screen only the ring replays.
    // SAFETY: the daemon this test started.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    std::fs::remove_file(&snap).expect("remove the saved screen");
    let port = h.start();
    let token = h.token();
    let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
    assert!(log.contains("screen=replayed"), "control: expected a ring replay");
    let replayed = read_screen(port, &token, &sid);
    assert!(replayed.iter().any(|x| x.starts_with("repaint-done")), "control: the replay lost the tail too");
    assert!(!has_hist(&replayed), "control: the ring alone still held hist=0..99; the restore steps prove nothing");

    // 4. Stop: the session ends and its saved screen goes. (One more
    // restart first, so there is a saved screen to remove.)
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    assert!(snap.is_file(), "detach saved no screen");
    let port = h.start();
    let (s, b) = http(port, "POST", &format!("/cli/daemon/stop?token={}", h.token()), "");
    assert_eq!(s, 200, "stop: {b}");
    h.wait_daemon_exit(Duration::from_secs(20));
    wait_for("the tui agent to end", Duration::from_secs(10), || (!alive(pid)).then_some(()));
    wait_for("ptyd to exit", Duration::from_secs(10), || (!alive(ptyd)).then_some(()));
    assert!(!snap.exists(), "a stopped session's saved screen was left behind");
    h.agent_pid = None;
    h.ptyd_pid = None;
    let _ = std::fs::remove_dir_all(&h.home);
}

/// T2 for the 0.46.5 default flip (P67): with no `K2_PTYD` and no
/// `terminal.ptyd` setting, agent sessions run under k2-ptyd and survive a
/// restart; the owner's `terminal.ptyd = off` sends NEW sessions back to
/// the in-process path (the agent is the daemon's own child) while the
/// session already under ptyd keeps running (P68).
#[test]
fn survival_is_on_by_default_and_the_owner_can_turn_it_off() {
    let mut h = Harness::new("def");
    h.ptyd_env = None;
    let port = h.start();
    let token = h.token();
    let ws = h.home.join("ws");
    let spawn = |port: u16, token: &str, name: &str, dir: &Path| -> String {
        let body = serde_json::json!({
            "agent_name": name,
            "cwd": ws.to_string_lossy(),
            "command": "k2-ptyd-test-agent",
            "args": ["survive", dir.to_string_lossy(), "200"],
        })
        .to_string();
        let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
        assert_eq!(s, 200, "v2 spawn {name}: {resp}");
        serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string()
    };
    let (s, b) = http(port, "GET", &format!("/cli/settings/get?token={token}"), "");
    assert_eq!(s, 200, "settings/get: {b}");
    let v: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert!(v["terminal"]["ptyd"].as_str().unwrap_or("").is_empty(), "a fresh home has no terminal.ptyd setting: {b}");

    let a = h.home.join("agent-a");
    let sid_a = spawn(port, &token, "tab-default", &a);
    let pid_a: i32 = wait_for("agent a pid", Duration::from_secs(15), || std::fs::read_to_string(a.join("pid")).ok()?.trim().parse().ok());
    h.agent_pid = Some(pid_a);
    let ptyd = h.ptyd_pid.expect("the default switch launched ptyd");
    assert_eq!(parent_pid(pid_a), ptyd, "by default a new agent runs under k2-ptyd");
    let (_, b) = http(port, "GET", &format!("/boot-status?token={token}"), "");
    assert!(b.contains("\"ptyd\":\"on\""), "boot-status: {b}");

    // A restart keeps it (the default, with nothing configured).
    // SAFETY: the daemon this test started.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    let port = h.start();
    let token = h.token();
    assert!(alive(pid_a), "the default-on agent died with the daemon");
    let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
    assert!(log.contains(&format!("adopted session={sid_a} ")), "not adopted");

    // The owner turns it off: new sessions are in-process again.
    let (s, b) = http(port, "POST", &format!("/cli/settings/update?token={token}"), r#"{"terminal":{"ptyd":"off"}}"#);
    assert_eq!(s, 200, "settings/update: {b}");
    let bdir = h.home.join("agent-b");
    spawn(port, &token, "tab-off", &bdir);
    let pid_b: i32 = wait_for("agent b pid", Duration::from_secs(15), || std::fs::read_to_string(bdir.join("pid")).ok()?.trim().parse().ok());
    assert_eq!(parent_pid(pid_b), h.daemon_pid(), "with terminal.ptyd=off a new agent is the daemon's own child");
    assert_eq!(parent_pid(pid_a), ptyd, "P68: the session already under ptyd stays there");

    // Stop: both end.
    let (s, b) = http(port, "POST", &format!("/cli/daemon/stop?token={}", h.token()), "");
    assert_eq!(s, 200, "stop: {b}");
    h.wait_daemon_exit(Duration::from_secs(20));
    wait_for("the ptyd agent to end after a stop", Duration::from_secs(10), || (!alive(pid_a)).then_some(()));
    wait_for("ptyd to exit after a stop", Duration::from_secs(10), || (!alive(ptyd)).then_some(()));
    // The in-process agent's terminal hung up with the daemon, as before
    // ptyd. (This fake agent traps SIGHUP to record it, so it lingers;
    // a real agent ends.)
    wait_for("the in-process agent's SIGHUP", Duration::from_secs(10), || bdir.join("sighup").exists().then_some(()));
    // SAFETY: the agent this test started.
    unsafe { libc::kill(pid_b, libc::SIGKILL) };
    h.agent_pid = None;
    h.ptyd_pid = None;
    let _ = std::fs::remove_dir_all(&h.home);
}

/// Security review F1: a remote-session grant shell never survives a
/// restart (it stays in-process: its grant binding is memory-only, so an
/// adopted one would be a shell `revoke`/`disable` can't end), and after
/// the restart revoke and disable report and end shells correctly.
#[test]
fn remote_session_grant_shells_do_not_survive_a_restart() {
    let mut h = Harness::new("rs");
    let port = h.start();
    let token = h.token();
    let post = |port: u16, path: &str, body: &str| -> serde_json::Value {
        let (s, b) = http(port, "POST", path, body);
        assert_eq!(s, 200, "{path}: {b}");
        serde_json::from_str(&b).unwrap_or_else(|e| panic!("{path} JSON {e}: {b}"))
    };
    post(port, &format!("/cli/remote-session/enable?token={token}"), "");
    let grant = |port: u16, token: &str| -> (String, String) {
        let v = post(port, &format!("/cli/remote-session/grant?token={token}"), r#"{"scope":"shell","ttlSeconds":1800,"label":"f1"}"#);
        (v["grant"]["id"].as_str().expect("grant id").to_string(), v["token"].as_str().expect("grant token").to_string())
    };
    let shell = |port: u16, gtok: &str| -> String {
        let v = post(port, &format!("/cli/remote-session/shell/spawn?token={gtok}"), "");
        v["sessionId"].as_str().unwrap_or_else(|| panic!("sessionId in {v}")).to_string()
    };
    let screen_status = |port: u16, token: &str, sid: &str| -> u16 {
        http(port, "GET", &format!("/cli/terminal/read?token={token}&id={sid}&lines=5"), "").0
    };
    let ptyd_log = |h: &Harness| std::fs::read_to_string(h.k2.join("logs/ptyd.log")).unwrap_or_default();

    let (_ga, gtok_a) = grant(port, &token);
    let sid_a = shell(port, &gtok_a);
    assert_eq!(screen_status(port, &token, &sid_a), 200, "the shell runs");
    assert!(!ptyd_log(&h).contains(&format!("sid={sid_a}")), "a grant shell must not be hosted by k2-ptyd");

    // A restart (SIGTERM, no stop intent: KeepAgents) ends the in-process
    // grant shell with the daemon.
    // SAFETY: the daemon this test started.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    let port = h.start();
    let token = h.token();
    assert_ne!(screen_status(port, &token, &sid_a), 200, "the grant shell outlived the restart");
    let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
    assert!(!log.contains(&format!("adopted session={sid_a}")), "the grant shell was adopted");

    // After the restart: a new shell is bound to its grant, so revoke ends
    // it (and says so), and disable then finds nothing left.
    let (gb, gtok_b) = grant(port, &token);
    let sid_b = shell(port, &gtok_b);
    assert_eq!(screen_status(port, &token, &sid_b), 200);
    let v = post(port, &format!("/cli/remote-session/revoke?token={token}"), &serde_json::json!({"id": gb}).to_string());
    assert_eq!(v["killedSessions"], 1, "revoke must end the grant's shell: {v}");
    wait_for("the revoked shell to end", Duration::from_secs(10), || (screen_status(port, &token, &sid_b) != 200).then_some(()));
    let v = post(port, &format!("/cli/remote-session/disable?token={token}"), "");
    assert_eq!(v["killedSessions"], 0, "nothing left for disable: {v}");
    // Drop ends this test's daemon and ptyd.
}

fn files_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

/// Security review F2 (a): a "reboot" — the daemon stops keeping its
/// agents (saved screen + carried row written), then everything dies with
/// the OS (ptyd and the agent killed) — leaves nothing behind: the next
/// boot finds no ptyd and still sweeps every saved screen and carried row.
/// `run/` is marked to be left out of backups.
#[test]
fn a_reboot_leaves_no_saved_screens_or_rows_behind() {
    let mut h = Harness::new("rb");
    let port = h.start();
    let token = h.token();
    let dir = h.home.join("agent");
    let body = serde_json::json!({"agent_name": "tab-rb", "cwd": h.home.join("ws").to_string_lossy(), "command": "k2-ptyd-test-agent", "args": ["survive", dir.to_string_lossy(), "50"]}).to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "spawn: {resp}");
    let sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let pid: i32 = wait_for("agent pid", Duration::from_secs(15), || std::fs::read_to_string(dir.join("pid")).ok()?.trim().parse().ok());
    h.agent_pid = Some(pid);
    let ptyd = h.ptyd_pid.expect("ptyd");
    // The daemon goes first (SIGTERM, no stop intent: it keeps the agent and
    // saves its screen and row) ...
    // SAFETY: the daemon, ptyd and agent this test started.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    let (term, act) = (h.k2.join("run/term"), h.k2.join("run/activity"));
    assert!(term.join(format!("{sid}.snap")).is_file(), "detach saved no screen");
    assert!(act.join(format!("{sid}.json")).is_file(), "detach carried no row");
    // ... then the OS ends everything else.
    unsafe {
        libc::kill(ptyd, libc::SIGKILL);
        libc::kill(pid, libc::SIGKILL);
    }
    wait_for("ptyd and the agent to die", Duration::from_secs(10), || (!alive(ptyd) && !alive(pid)).then_some(()));
    let _ = std::fs::remove_file(h.k2.join("run/ptyd/lock"));
    h.ptyd_pid = None;
    h.agent_pid = None;
    h.start();
    let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
    assert!(!log.contains("adopted session="), "nothing to adopt after a reboot");
    assert!(files_in(&term).is_empty(), "saved screens outlived their sessions: {:?}", files_in(&term));
    assert!(files_in(&act).is_empty(), "carried rows outlived their sessions: {:?}", files_in(&act));
    // Backups: the cache-dir tag, and Time Machine's exclusion on macOS.
    let tag = std::fs::read_to_string(h.k2.join("run/CACHEDIR.TAG")).expect("run/CACHEDIR.TAG");
    assert!(tag.starts_with("Signature: 8a477f597d28d172789f06886806bc55"));
    if cfg!(target_os = "macos") {
        let out = Command::new("/usr/bin/tmutil").arg("isexcluded").arg(h.k2.join("run")).output().expect("tmutil isexcluded");
        assert!(String::from_utf8_lossy(&out.stdout).contains("[Excluded]"), "run/ not excluded from Time Machine: {out:?}");
    }
}

/// Security review F2 (b): a checkpoint writer in flight when the session
/// ends can't re-create its saved screen. Checkpoints every 200 ms and a
/// writer stretched to 1.5 s (debug-only knobs) make the race certain; the
/// session's exit cleanup waits for the writer, then removes the file.
#[test]
fn a_checkpoint_never_recreates_a_saved_screen_after_the_session_ends() {
    let mut h = Harness::new("ck");
    h.extra_env.push(("K2_PTYD_TEST_CKPT_MS".into(), "200".into()));
    h.extra_env.push(("K2_PTYD_TEST_CKPT_DELAY_MS".into(), "1500".into()));
    let port = h.start();
    let token = h.token();
    // Two seconds of output, then exit.
    let body = serde_json::json!({
        "agent_name": "tab-ck",
        "cwd": h.home.join("ws").to_string_lossy(),
        "command": "k2-ptyd-test-agent",
        "args": ["lines", "20", "100"],
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "spawn: {resp}");
    let sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let snap = h.k2.join(format!("run/term/{sid}.snap"));
    wait_for("a checkpoint while the session runs", Duration::from_secs(10), || snap.is_file().then_some(()));
    let ptyd_log = h.k2.join("logs/ptyd.log");
    wait_for("the session to exit", Duration::from_secs(20), || {
        std::fs::read_to_string(&ptyd_log).ok().filter(|l| l.contains(&format!("exit sid={sid}")) || l.contains(&format!("exited sid={sid}"))).map(|_| ())
            .or_else(|| (http(port, "GET", &format!("/cli/terminal/read?token={token}&id={sid}&lines=5"), "").0 == 404).then_some(()))
    });
    // Longer than the stretched writer: anything in flight has landed.
    std::thread::sleep(Duration::from_secs(4));
    assert!(!snap.exists(), "a checkpoint re-created the saved screen after the session ended");
}

/// An agent that writes faster than the daemon drains overruns ptyd's
/// ring again and again (here a 256 KiB ring, debug-only knob, and 24 MiB
/// of repaints). The session must ride every overrun: it stays registered,
/// the agent never gets a hang-up, and the live tail reaches the screen.
/// (Linux CI caught a single reattach overrunning again before its reply
/// was read, which ended the session.)
#[test]
fn a_session_rides_repeated_overruns() {
    let mut h = Harness::new("ov");
    h.extra_env.push(("K2_PTYD_TEST_RING_BYTES".into(), (256 * 1024).to_string()));
    let port = h.start();
    let token = h.token();
    let dir = h.home.join("flood");
    let body = serde_json::json!({
        "agent_name": "tab-flood",
        "cwd": h.home.join("ws").to_string_lossy(),
        "command": "k2-ptyd-test-agent",
        "args": ["repaint", dir.to_string_lossy(), "24"],
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "spawn: {resp}");
    let sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let pid: i32 = wait_for("flood agent pid", Duration::from_secs(15), || std::fs::read_to_string(dir.join("pid")).ok()?.trim().parse().ok());
    h.agent_pid = Some(pid);
    wait_for("the flood's last line on screen", Duration::from_secs(120), || {
        read_screen(port, &token, &sid).iter().any(|l| l.starts_with("repaint-done")).then_some(())
    });
    assert!(alive(pid), "the flooding agent died");
    let ptyd_log = std::fs::read_to_string(h.k2.join("logs/ptyd.log")).unwrap_or_default();
    assert!(ptyd_log.contains(&format!("overrun sid={sid}")), "no overrun happened; the test proves nothing");
    assert!(!ptyd_log.contains(&format!("exited sid={sid}")), "the session ended during the flood");
}

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Wait until the agent received exactly `n` wakes; fail with what it got.
fn wait_for_pastes(dir: &Path, n: usize, what: &str) {
    let t = Instant::now();
    while pastes(dir) != n {
        if t.elapsed() > Duration::from_secs(15) {
            let raw = std::fs::read(dir.join("stdin")).unwrap_or_default();
            panic!("{what}: the agent received {} wake(s), want {n}; its stdin: {:?}", pastes(dir), String::from_utf8_lossy(&raw));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The heartbeat's fire audit rows, oldest first: (decision, reason).
fn hb_fires(db: &Path, project_id: &str, name: &str) -> Vec<(String, String)> {
    let conn = rusqlite::Connection::open(db).expect("open the daemon DB");
    let mut st = conn
        .prepare("SELECT decision, COALESCE(reason, '') FROM heartbeat_fires WHERE project_id = ?1 AND schedule_name = ?2 ORDER BY id")
        .expect("prepare");
    let rows = st
        .query_map(rusqlite::params![project_id, name], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .expect("query fires")
        .collect::<rusqlite::Result<Vec<_>>>()
        .expect("fire rows");
    rows
}

fn fired_count(fires: &[(String, String)]) -> usize {
    fires.iter().filter(|(d, _)| d == "fired" || d == "fired_catchup").count()
}

/// Wake deliveries the agent received: the WAKEUP.md text, once per wake
/// (framed as a paste or not, depending on whether the agent had turned
/// bracketed paste on yet).
fn pastes(dir: &Path) -> usize {
    let raw = std::fs::read(dir.join("stdin")).unwrap_or_default();
    let m = b"Check the queue and report.";
    raw.windows(m.len()).filter(|w| *w == m).count()
}

/// The boot overdue scan (3 s after ready) has started, and a due scan of
/// the test's own got past it and fired nothing. A scan that arrives
/// while the boot scan holds the project answers `tick_in_progress`, so
/// the first one that doesn't is the barrier: the boot scan is done (or
/// this one ran first and the boot scan follows it).
fn boot_scan_started_and_a_tick_fires_nothing(h: &Harness, port: u16, wsq: &str) {
    let log = h.home.join(format!("daemon-{}.log", h.boots));
    wait_for("the boot overdue scan to start", Duration::from_secs(30), || {
        std::fs::read_to_string(&log).ok()?.contains("[daemon/heartbeat-monitor] boot overdue scan").then_some(())
    });
    let token = h.token();
    let tick = wait_for("a scheduler tick past the boot scan", Duration::from_secs(30), || {
        let (s, b) = http(port, "POST", &format!("/cli/scheduler-tick?token={token}&project={wsq}"), "");
        assert_eq!(s, 200, "scheduler-tick: {b}");
        let v: serde_json::Value = serde_json::from_str(&b).unwrap_or_else(|e| panic!("scheduler-tick JSON {e}: {b}"));
        assert!(v.get("error").is_none(), "scheduler-tick: {v}");
        match v.get("skipped") {
            None => Some(v),
            Some(why) if why == "tick_in_progress" => None,
            Some(why) => panic!("scheduler-tick skipped for another reason ({why}): {v}"),
        }
    });
    assert_eq!(tick["count"], 0, "a scheduler tick after a restart fired something: {tick}");
    assert_eq!(tick["heartbeats"], serde_json::json!([]), "a scheduler tick after a restart fired a heartbeat: {tick}");
}

/// T1 (PRD §12 item 13, P29, P33, P79): a heartbeat agent survives daemon
/// restarts and a restart never fires it twice.
///
/// The heartbeat uses the default delivery for new heartbeats: into the
/// workspace's pinned session (`use_workspace_session`).
///
/// 1. A manual fire starts the workspace's agent under ptyd and wakes it.
/// 2. SIGTERM restart: the agent is adopted, the workspace session's
///    `active_terminal_id` still names it (P79), and the boot overdue scan
///    fires nothing (the slot already fired): one fire, one wake.
/// 3. The slot comes due while the daemon is down (`last_fired` moved back
///    2 h): the next boot's overdue scan fires it INTO the adopted session
///    (`active_terminal_id` → that session), spawning nothing (P29): same
///    pid, two wakes.
/// 4. kill -9 restart: still two fires and two wakes (no double fire).
/// 5. Stop: the agent ends.
#[test]
fn a_restart_never_fires_a_heartbeat_twice_and_fires_land_in_the_adopted_agent() {
    let mut h = Harness::new("hb");
    let mut port = h.start();
    let token = h.token();
    const HB_WS: &str = "hbsurvive";
    let ws = h.home.join(HB_WS);
    let dir = h.home.join("hbagent");
    std::fs::create_dir_all(&ws).unwrap();
    let persona = k2_core::workspace::agent_identity::workspace_agent_md_path(&ws.to_string_lossy());
    std::fs::create_dir_all(persona.parent().expect("persona dir")).unwrap();
    std::fs::write(&persona, format!("---\nname: {HB_WS}\n---\n# {HB_WS}\n")).unwrap();
    let (s, b) = http(port, "POST", &format!("/cli/projects/create?token={token}"), &serde_json::json!({"name": HB_WS, "path": ws.to_string_lossy()}).to_string());
    assert_eq!(s, 200, "projects/create: {b}");
    let project_id = serde_json::from_str::<serde_json::Value>(&b).unwrap()["id"].as_str().unwrap_or_else(|| panic!("project id in {b}")).to_string();
    // The workspace's agent is the fake agent: slow output (the wake's
    // quiescence check passes between lines) and bracketed paste on.
    let preset = uuid::Uuid::new_v4().to_string();
    let command = format!("k2-ptyd-test-agent survive {} 1000 paste", dir.display());
    let (s, b) = http(port, "POST", &format!("/cli/presets/create?token={token}"), &serde_json::json!({"id": preset, "label": "hb-agent", "command": command}).to_string());
    assert_eq!(s, 200, "presets/create: {b}");
    let (s, b) = http(port, "POST", &format!("/cli/projects/update?token={token}"), &serde_json::json!({"id": project_id, "defaultAgent": preset}).to_string());
    assert_eq!(s, 200, "projects/update: {b}");
    let wsq = enc(&ws.to_string_lossy());
    // A heartbeat wakes the workspace's agent: give it one (`k2 settings --mode custom`).
    let (s, b) = http(port, "POST", &format!("/cli/mode?token={token}&project={wsq}&set=custom"), "");
    assert_eq!(s, 200, "mode custom: {b}");
    let (s, b) = http(
        port,
        "POST",
        &format!(
            "/cli/heartbeat/add?token={token}&project={wsq}&name=hb1&frequency=hourly&spec={}&instructions={}",
            enc(r#"{"every_seconds":3600}"#),
            enc("Check the queue and report.")
        ),
        "",
    );
    assert_eq!(s, 200, "heartbeat/add: {b}");
    let db = k2_core::db::resolve_home_db_path(&h.k2);
    // New heartbeats deliver into the workspace's pinned session
    // (use_workspace_session): its `workspace_sessions` row carries the
    // live-session stamp the next fire injects through (P79's canonical
    // stamp).
    let stamp = |db: &Path| -> (Option<String>, Option<String>) {
        let conn = rusqlite::Connection::open(db).expect("open the daemon DB");
        let hb_last: Option<String> = conn
            .query_row(
                "SELECT last_fired FROM workspace_heartbeats WHERE project_id = ?1 AND name = 'hb1'",
                rusqlite::params![project_id],
                |r| r.get(0),
            )
            .expect("heartbeat row");
        let active: Option<String> = conn
            .query_row(
                "SELECT active_terminal_id FROM workspace_sessions WHERE project_id = ?1 AND active_terminal_id IS NOT NULL LIMIT 1",
                rusqlite::params![project_id],
                |r| r.get(0),
            )
            .unwrap_or(None);
        (active, hb_last)
    };

    // 1. A manual fire: the workspace's agent spawns under ptyd and gets
    // the wake.
    let (s, b) = http(port, "POST", &format!("/cli/heartbeat/fire?token={token}&project={wsq}&name=hb1"), "");
    assert_eq!(s, 200, "heartbeat/fire: {b}");
    let fire: serde_json::Value = serde_json::from_str(&b).unwrap_or_else(|e| panic!("fire JSON {e}: {b}"));
    assert_eq!(fire["success"], true, "first fire: {b}");
    assert!(fire["branch"].as_str().is_some_and(|br| br.starts_with("workspace_session:")), "first fire: {b}");
    let sid = fire["targetSessionId"].as_str().filter(|s| !s.is_empty()).unwrap_or_else(|| panic!("targetSessionId in {b}")).to_string();
    let pid: i32 = wait_for("heartbeat agent pid", Duration::from_secs(15), || std::fs::read_to_string(dir.join("pid")).ok()?.trim().parse().ok());
    h.agent_pid = Some(pid);
    let ptyd = h.ptyd_pid.expect("ptyd launched");
    assert_ptyd_binary(&h.k2);
    assert_eq!(parent_pid(pid), ptyd, "the heartbeat agent runs under k2-ptyd");
    wait_for_pastes(&dir, 1, "the first wake");
    assert_eq!(fired_count(&hb_fires(&db, &project_id, "hb1")), 1);
    assert_eq!(stamp(&db).0.as_deref(), Some(sid.as_str()), "the fire stamped its session");

    // 2. SIGTERM restart: adopted, stamp kept, nothing fires.
    // SAFETY: the daemon this test started.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    assert!(alive(pid), "the heartbeat agent died with the daemon");
    port = h.start();
    let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
    assert!(log.contains(&format!("adopted session={sid}")), "the heartbeat session was not adopted");
    assert_eq!(stamp(&db).0.as_deref(), Some(sid.as_str()), "P79: the boot sweep cleared the adopted heartbeat's stamp");
    // The boot overdue scan runs 3 s after ready: wait until it and a scan
    // of our own are past, then a short real window for a late fire.
    boot_scan_started_and_a_tick_fires_nothing(&h, port, &wsq);
    std::thread::sleep(Duration::from_secs(2));
    let fires = hb_fires(&db, &project_id, "hb1");
    assert_eq!(fired_count(&fires), 1, "a restart fired the heartbeat again: {fires:?}");
    assert_eq!(pastes(&dir), 1, "a restart delivered the wake again");
    assert_eq!(std::fs::read_to_string(dir.join("pid")).unwrap().trim(), pid.to_string(), "a second heartbeat agent started");
    assert!(alive(pid));

    // 3. The slot comes due while the daemon is down: the boot's overdue
    // fire goes INTO the adopted agent.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    {
        let conn = rusqlite::Connection::open(&db).expect("open the daemon DB");
        let two_hours_ago = (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339();
        let n = conn
            .execute("UPDATE workspace_heartbeats SET last_fired = ?1 WHERE project_id = ?2 AND name = 'hb1'", rusqlite::params![two_hours_ago, project_id])
            .expect("move last_fired back");
        assert_eq!(n, 1);
    }
    h.start();
    let fires = wait_for("the boot overdue fire", Duration::from_secs(40), || {
        let f = hb_fires(&db, &project_id, "hb1");
        (fired_count(&f) >= 2).then_some(f)
    });
    assert_eq!(fired_count(&fires), 2, "{fires:?}");
    let last = fires.iter().rev().find(|(d, _)| d.starts_with("fired")).expect("a fired row");
    assert!(last.1.contains(&format!("active_terminal_id → {sid}")), "P29: the boot fire did not land in the adopted session: {last:?}");
    wait_for_pastes(&dir, 2, "the second wake");
    assert_eq!(std::fs::read_to_string(dir.join("pid")).unwrap().trim(), pid.to_string(), "the boot fire spawned a new agent");
    assert_eq!(parent_pid(pid), ptyd);

    // 4. A crash restart right after: no double fire.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGKILL) };
    h.wait_daemon_exit(Duration::from_secs(20));
    port = h.start();
    boot_scan_started_and_a_tick_fires_nothing(&h, port, &wsq);
    std::thread::sleep(Duration::from_secs(2));
    let fires = hb_fires(&db, &project_id, "hb1");
    assert_eq!(fired_count(&fires), 2, "a crash restart fired the heartbeat again: {fires:?}");
    assert_eq!(pastes(&dir), 2, "a crash restart delivered the wake again");
    assert!(alive(pid));
    assert_eq!(stamp(&db).0.as_deref(), Some(sid.as_str()));

    // 5. A stop ends it.
    let (s, b) = http(port, "POST", &format!("/cli/daemon/stop?token={}", h.token()), "");
    assert_eq!(s, 200, "stop: {b}");
    h.wait_daemon_exit(Duration::from_secs(20));
    wait_for("the heartbeat agent to end after a stop", Duration::from_secs(10), || (!alive(pid)).then_some(()));
    wait_for("ptyd to exit after a stop", Duration::from_secs(10), || (!alive(ptyd)).then_some(()));
    h.agent_pid = None;
    h.ptyd_pid = None;
    let _ = std::fs::remove_dir_all(&h.home);
}

/// S7 (PRD §7.10, P63–P65): a restarted daemon that finds an OLDER ptyd
/// below its minimum upgrades it in place (exec) at B0, then adopts. The
/// agent keeps running under the same ptyd pid, no `seq` line is lost or
/// doubled, unattended stdin stays empty (P75), and the next restart does
/// not upgrade again.
///
/// The "old" ptyd is pre-launched before the first daemon boot:
/// `K2_PTYD_PRELAUNCH_BIN` (the compatibility run sets a 0.46.3/0.46.4
/// k2-ptyd), else this tree's debug k2-ptyd reporting 0.0.1
/// (`K2_PTYD_TEST_VERSION`). A 0.1.x ptyd can't exec-upgrade: it answers
/// `unsupported`, and the daemon must keep it and adopt as before (P66).
#[test]
fn a_restart_upgrades_an_old_ptyd_in_place_or_keeps_one_that_cannot() {
    let mut h = Harness::new("up");
    let pre = input("K2_PTYD_PRELAUNCH_BIN").unwrap_or_else(|| bin("K2_PTYD_BIN", "k2-ptyd"));
    assert!(pre.is_file(), "K2_PTYD_PRELAUNCH_BIN {} is not a file", pre.display());
    let out = Command::new(&pre).arg("--version").output().expect("prelaunch --version");
    let real = k2_core::terminal::ptyd::client::parse_version_line(&String::from_utf8_lossy(&out.stdout))
        .unwrap_or_else(|| panic!("{} is not a k2-ptyd: {out:?}", pre.display()));
    let can_upgrade = k2_ptyd::proto::parse_version(&real) >= Some((0, 2, 0));
    // A ptyd that can upgrade is told to look old; an old one IS old.
    let running = if can_upgrade { "0.0.1".to_string() } else { real.clone() };
    let head = k2_ptyd::proto::PTYD_VERSION;
    let st = Command::new(&pre)
        .arg("--launch")
        .env_clear()
        .env("K2_HOME", &h.k2)
        .env("HOME", &h.home)
        .env("PATH", "/usr/bin:/bin")
        .env("TMPDIR", h.home.join("tmp"))
        .env("K2_PTYD_TEST_VERSION", "0.0.1")
        .status()
        .expect("launch the old ptyd");
    assert!(st.success(), "prelaunch: {st}");
    let ptyd: i32 = wait_for("the old ptyd's lock", Duration::from_secs(10), || {
        std::fs::read_to_string(h.k2.join("run/ptyd/lock")).ok()?.trim().parse().ok()
    });
    h.ptyd_pid = Some(ptyd);

    // Boot 1: the minimum is the running version: no upgrade.
    h.extra_env = vec![("K2_PTYD_TEST_MIN_VERSION".into(), running.clone())];
    let port = h.start();
    let token = h.token();
    let log1 = std::fs::read_to_string(h.home.join("daemon-1.log")).unwrap_or_default();
    assert!(log1.contains(&format!("owner connected (ptyd v{running}")), "boot 1 did not use the prelaunched ptyd");
    assert!(!log1.contains("upgrading k2-ptyd"), "boot 1 upgraded although the ptyd was at the minimum");
    let ptyd_log1 = std::fs::read_to_string(h.k2.join("logs/ptyd.log")).unwrap_or_default();
    assert!(ptyd_log1.contains(&format!("start v{real} ")), "the prelaunched k2-ptyd {} (v{real}) is not the one running:\n{ptyd_log1}", pre.display());
    let dir = h.home.join("agent-up");
    let body = serde_json::json!({
        "agent_name": "tab-upgrade",
        "cwd": h.home.join("ws").to_string_lossy(),
        "command": "k2-ptyd-test-agent",
        "args": ["survive", dir.to_string_lossy(), "50"],
        "cols": 100,
        "rows": 30,
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "v2 spawn: {resp}");
    let sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let pid: i32 = wait_for("agent pid file", Duration::from_secs(15), || std::fs::read_to_string(dir.join("pid")).ok()?.trim().parse().ok());
    h.agent_pid = Some(pid);
    assert_eq!(parent_pid(pid), ptyd, "the agent runs under the prelaunched ptyd");
    let mut past = assert_no_gap(port, &token, &sid, 0, "spawn");

    // Boot 2: the minimum is now this tree's version: B0 upgrades (or, for
    // a 0.1.x ptyd, tries and keeps it), then B1 adopts.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    assert!(alive(pid) && alive(ptyd), "agent and ptyd outlive the daemon");
    std::thread::sleep(Duration::from_millis(500));
    h.extra_env = vec![("K2_PTYD_TEST_MIN_VERSION".into(), head.to_string())];
    let port = h.start();
    let token = h.token();
    let log2 = std::fs::read_to_string(h.home.join("daemon-2.log")).unwrap_or_default();
    let ptyd_log = std::fs::read_to_string(h.k2.join("logs/ptyd.log")).unwrap_or_default();
    if can_upgrade {
        assert!(log2.contains(&format!("upgraded k2-ptyd in place: v{running} -> v{head}")), "boot 2 did not upgrade ptyd:\n{log2}");
        assert!(ptyd_log.contains(&format!("upgrade: v{head} -> v{head}")) && ptyd_log.contains("resumed v"), "{ptyd_log}");
    } else {
        assert!(log2.contains("k2-ptyd upgrade not done (unsupported"), "boot 2 should try, be refused and keep the old ptyd:\n{log2}");
    }
    assert_eq!(std::fs::read_to_string(h.k2.join("run/ptyd/lock")).unwrap().trim(), ptyd.to_string(), "same ptyd process");
    assert!(alive(pid), "the agent died in the upgrade");
    assert_eq!(parent_pid(pid), ptyd, "still the same ptyd's child (waitpid parent kept)");
    assert!(!dir.join("sighup").exists(), "the agent got a SIGHUP");
    assert!(log2.contains(&format!("adopted session={sid}")), "boot 2 did not adopt the session:\n{log2}");
    past = assert_no_gap(port, &token, &sid, past, "the upgrade restart");
    let stdin = std::fs::read(dir.join("stdin")).unwrap_or_default();
    assert!(stdin.is_empty(), "unsolicited bytes reached the agent across the upgrade: {stdin:?}");
    let (s, b) = http(port, "GET", &format!("/boot-status?token={token}"), "");
    assert_eq!(s, 200, "boot-status: {b}");
    let bs: serde_json::Value = serde_json::from_str(&b).unwrap();
    assert_eq!((bs["ptyd"].as_str(), bs["adopted"].as_u64()), (Some("on"), Some(1)), "{b}");

    // Boot 3: a plain restart. An upgraded ptyd is current now: no second
    // upgrade; an old one is tried again and kept again.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    let port = h.start();
    let token = h.token();
    let log3 = std::fs::read_to_string(h.home.join("daemon-3.log")).unwrap_or_default();
    if can_upgrade {
        assert!(!log3.contains("upgrading k2-ptyd"), "boot 3 upgraded an already-current ptyd:\n{log3}");
        assert!(log3.contains(&format!("owner connected (ptyd v{head}")), "{log3}");
    }
    assert!(alive(pid));
    assert_no_gap(port, &token, &sid, past, "the restart after the upgrade");
    assert!(std::fs::read(dir.join("stdin")).unwrap_or_default().is_empty(), "unsolicited stdin after boot 3");

    let (s, b) = http(port, "POST", &format!("/cli/daemon/stop?token={token}"), "");
    assert_eq!(s, 200, "stop: {b}");
    h.wait_daemon_exit(Duration::from_secs(20));
    wait_for("the agent to end after a stop", Duration::from_secs(10), || (!alive(pid)).then_some(()));
    wait_for("ptyd to exit after a stop", Duration::from_secs(10), || (!alive(ptyd)).then_some(()));
    h.agent_pid = None;
    h.ptyd_pid = None;
    let _ = std::fs::remove_dir_all(&h.home);
}

/// One HTTP/1.1 request with a session passport as the Bearer (an agent's
/// own `k2` call over TCP); (status, body).
fn http_bearer(port: u16, method: &str, path: &str, bearer: &str, body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {bearer}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).to_string();
    let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (status, text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

/// GH#81: a `k2 thread secret --scope session --delivery file --ttl 2h`
/// saved for an agent session that survived a daemon restart in k2-ptyd
/// (adopted at boot) must stay: its file in `$K2_SECRETS_DIR` and the vault
/// entry, across the vault's minute sweeps, for as long as the session
/// runs. In the field both were gone about 45 s after delivery. A session
/// that really ends still loses its secrets dir and the file.
#[test]
fn a_session_card_file_outlives_the_sweeps_after_adoption_and_goes_with_the_session() {
    const NAME: &str = "card_oauth_code";
    const VALUE: &str = "k2test-gh81-one-time-code";
    let mut h = Harness::new("card");
    let port = h.start();
    let token = h.token();
    let ws = h.home.join(WS);
    std::fs::create_dir_all(&ws).unwrap();
    let persona = k2_core::workspace::agent_identity::workspace_agent_md_path(&ws.to_string_lossy());
    std::fs::create_dir_all(persona.parent().expect("persona dir")).unwrap();
    std::fs::write(&persona, format!("---\nname: {WS}\n---\n# {WS}\n")).unwrap();
    let (s, b) = http(port, "POST", &format!("/cli/projects/create?token={token}"), &serde_json::json!({"name": WS, "path": ws.to_string_lossy()}).to_string());
    assert_eq!(s, 200, "projects/create: {b}");
    let project_id = serde_json::from_str::<serde_json::Value>(&b).unwrap()["id"].as_str().unwrap_or_else(|| panic!("project id in {b}")).to_string();
    let preset = uuid::Uuid::new_v4().to_string();
    let (s, b) = http(port, "POST", &format!("/cli/presets/create?token={token}"), &serde_json::json!({"id": preset, "label": "card-agent", "command": "k2-ptyd-test-agent"}).to_string());
    assert_eq!(s, 200, "presets/create: {b}");
    let (s, b) = http(port, "POST", &format!("/cli/projects/update?token={token}"), &serde_json::json!({"id": project_id, "defaultAgent": preset}).to_string());
    assert_eq!(s, 200, "projects/update: {b}");

    // The agent: records its env (passport, secrets dir) and keeps running.
    let probe = h.home.join("card-probe.json");
    let body = serde_json::json!({
        "agent_name": "tab-card",
        "cwd": ws.to_string_lossy(),
        "command": "k2-ptyd-test-agent",
        "args": ["probe", probe.to_string_lossy()],
        "cols": 100,
        "rows": 30,
    })
    .to_string();
    let (s, resp) = http(port, "POST", &format!("/cli/sessions/v2/spawn?token={token}"), &body);
    assert_eq!(s, 200, "v2 spawn: {resp}");
    let sid = serde_json::from_str::<serde_json::Value>(&resp).unwrap()["sessionId"].as_str().expect("sessionId").to_string();
    let env: serde_json::Value = wait_for("the agent's env probe", Duration::from_secs(15), || serde_json::from_str(&std::fs::read_to_string(&probe).ok()?).ok());
    let pid = env["pid"].as_i64().expect("pid") as i32;
    h.agent_pid = Some(pid);
    let env_of = |k: &str| env["env"].as_array().expect("env").iter().find(|p| p[0] == k).and_then(|p| p[1].as_str()).unwrap_or_else(|| panic!("the agent has no {k}")).to_string();
    let passport = env_of("K2_HOOK_TOKEN");
    let secrets = PathBuf::from(env_of("K2_SECRETS_DIR"));
    assert!(secrets.is_dir(), "the agent's secrets dir {} is there at spawn", secrets.display());
    let ptyd = h.ptyd_pid.expect("ptyd launched (the switch is on)");
    assert_eq!(parent_pid(pid), ptyd, "the agent runs under k2-ptyd");

    // A restart that keeps the agent: the next daemon adopts it.
    // SAFETY: the daemon this test started.
    unsafe { libc::kill(h.daemon_pid(), libc::SIGTERM) };
    h.wait_daemon_exit(Duration::from_secs(20));
    let port = h.start();
    let token = h.token();
    assert!(alive(pid), "the agent died with the daemon");
    let log = std::fs::read_to_string(h.home.join(format!("daemon-{}.log", h.boots))).unwrap_or_default();
    assert!(log.contains(&format!("adopted session={sid} ")), "the session was not adopted");
    assert!(secrets.is_dir(), "the adopted session's secrets dir survived the restart");

    // The adopted agent asks for a session-scope file secret; a person saves it.
    let ask = serde_json::json!({"addr": WS, "name": NAME, "scope": "session", "delivery": "file", "ttl": "2h", "kind": "generic", "from": "k2", "dest": "vault"});
    let (s, b) = http_bearer(port, "POST", "/cli/thread/secret", &passport, &ask.to_string());
    assert_eq!(s, 200, "the adopted session's secret card: {b}");
    let card = serde_json::from_str::<serde_json::Value>(&b).unwrap()["id"].as_str().unwrap_or_else(|| panic!("card id in {b}")).to_string();
    let save = serde_json::json!({"addr": WS, "id": card, "secret": VALUE, "disclosed": "1"});
    let (s, b) = http(port, "POST", &format!("/cli/thread/answer?token={token}"), &save.to_string());
    assert_eq!(s, 200, "Save on the card: {b}");
    assert!(!b.contains(VALUE), "the value never rides a response");
    let file = secrets.join(NAME);
    assert_eq!(std::fs::read_to_string(&file).unwrap_or_else(|e| panic!("the file is there at once: {e}: {b}")), VALUE);
    let show = |port: u16| http_bearer(port, "GET", &format!("/cli/vault/show?name={NAME}&scope=session"), &passport, "");
    let (s, b) = show(port);
    assert_eq!(s, 200, "k2 vault show {NAME} --scope session right after Save: {b}");

    // At least two of the vault's minute sweeps (sweep_dead, the live
    // sweep, the expiry tick): the file and the entry stay.
    let until = Instant::now() + Duration::from_secs(135);
    while Instant::now() < until {
        assert!(alive(pid), "the agent is still running");
        let got = std::fs::read_to_string(&file).map_err(|e| e.kind());
        assert!(
            got.as_deref() == Ok(VALUE),
            "GH#81: the session-scope file went while its adopted session still runs ({:?} left of the wait): {got:?}; secrets dir there: {}",
            until.saturating_duration_since(Instant::now()),
            secrets.is_dir()
        );
        std::thread::sleep(Duration::from_secs(1));
    }
    let (s, b) = show(port);
    assert_eq!(s, 200, "GH#81: k2 vault show {NAME} --scope session after the sweeps: {b}");
    let (s, b) = http_bearer(port, "POST", "/cli/vault/sync", &passport, "{}");
    assert_eq!(s, 200, "k2 vault sync: {b}");
    assert_eq!(std::fs::read_to_string(&file).map_err(|e| e.kind()).as_deref(), Ok(VALUE), "the file is still there after k2 vault sync: {b}");

    // The session really ends: its secrets dir and the file go.
    let (s, b) = http(port, "POST", &format!("/cli/sessions/v2/close?token={token}"), &serde_json::json!({"agent_name": "tab-card", "force": true}).to_string());
    assert_eq!(s, 200, "close tab-card: {b}");
    wait_for("the agent to end after its close", Duration::from_secs(15), || (!alive(pid)).then_some(()));
    h.agent_pid = None;
    wait_for("the ended session's secrets dir to go", Duration::from_secs(90), || (!secrets.exists()).then_some(()));
    assert!(!file.exists(), "the ended session's file is gone");

    let (s, b) = http(port, "POST", &format!("/cli/daemon/stop?token={}", h.token()), "");
    assert_eq!(s, 200, "stop: {b}");
    h.wait_daemon_exit(Duration::from_secs(20));
    wait_for("ptyd to exit after a stop", Duration::from_secs(10), || (!alive(ptyd)).then_some(()));
    h.ptyd_pid = None;
    let _ = std::fs::remove_dir_all(&h.home);
}
