//! Shared harness for the App runtime's headless tests
//! (`prd-k2-app-runtime-v1` §12, AR27: one fixture, not another copy per
//! test file). An in-process daemon on a temp `$HOME` with `K2_APPS=1`,
//! loopback HTTP helpers, workspaces, passports, and App folders.
//!
//! Never the real `~/.k2`, never the keychain, never a real agent CLI.

#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use k2_core::session::SessionId;
use k2_core::test_env::{EnvVar, TempHome};
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use rusqlite::params;
use serde_json::Value;

pub const OWNER: &str = "owner-token-apps-runtime";

pub struct Env {
    pub home: TempHome,
    _vars: Vec<EnvVar>,
}

impl Env {
    pub fn path(&self) -> &Path {
        self.home.path()
    }

    /// The folder this build's code reads as its home under this temp
    /// HOME ([`brand_home`]): `.k2`, or brand k5's own `.k5`.
    pub fn k2_dir(&self) -> PathBuf {
        brand_home(self.path())
    }
}

/// The folder this build's code takes as its home in the user home
/// `home`: `<home>/.k2`; in a brand-k5 build on a fresh computer (no K2
/// home beside it) K5's own `<home>/.k5` (`k5_bridge::home_choice`). Never
/// the override: the caller chose the home.
pub fn brand_home(home: &Path) -> PathBuf {
    k2_core::paths::k2_home_from(None, || Some(home.to_path_buf()))
        .expect("no override is read here")
        .expect("a user home was given")
}

/// An App (and a `k2 publish --cmd` service) leads its own session, so it
/// outlives the test process by design: that is how it survives a daemon
/// restart. A test that ended with one running left it behind for good
/// (the 10-29 soak: seven `python3 server.py` held its systemd scope open
/// after it finished). This ends them with the test, passing or panicking.
impl Drop for Env {
    fn drop(&mut self) {
        stop_every_app_in_this_process();
        k2_daemon::publish_runtime::kill_all_live_children();
        reap_apps_under(self.path());
    }
}

/// The orderly way: this process's supervisor stops what it runs, so it
/// doesn't take the next step for a crash and restart it.
fn stop_every_app_in_this_process() {
    let Some(db) = k2_core::db::try_shared() else { return };
    let apps = {
        let conn = db.lock();
        k2_core::deploy::store::list_apps(&conn, None)
    };
    let apps = match apps {
        Ok(apps) => apps,
        Err(e) => {
            eprintln!("cleanup: listing Apps: {e}");
            return;
        }
    };
    for app in apps.iter().filter(|a| a.state != k2_core::deploy::store::STATE_STOPPED) {
        if let Err(f) = k2_daemon::apps::supervisor::stop_app(app, "test-cleanup") {
            eprintln!("cleanup: stopping {}: {}", app.app_id, f.message);
        }
        k2_daemon::apps::supervisor::forget(&app.app_id);
    }
}

/// Whatever is still up under `home` (a deploy still running, or a real
/// `k2-daemon` child that was killed): each instance records its pid in
/// `~/.k2/apps/<id>/run/<deployment>.json`, and leads its own process group.
#[cfg(unix)]
pub fn reap_apps_under(home: &Path) {
    let Ok(apps) = std::fs::read_dir(brand_home(home).join("apps")) else { return };
    for app in apps.flatten() {
        let Ok(runs) = std::fs::read_dir(app.path().join("run")) else { continue };
        for run in runs.flatten() {
            let Some(pid) = std::fs::read(run.path())
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v["pid"].as_i64())
            else {
                continue;
            };
            let pid = pid as i32;
            // SAFETY: signals only; a pid that no longer leads its own group
            // is not this App's.
            unsafe {
                if pid > 0 && libc::getpgid(pid) == pid {
                    libc::killpg(pid, libc::SIGKILL);
                }
            }
        }
    }
}

/// Windows: an App's Job Object is kill-on-close, so it ends with this process.
#[cfg(not(unix))]
pub fn reap_apps_under(_home: &Path) {}

/// A temp `$HOME` (short path), the preview flag on, and fast deploy
/// timings for tests. Holds the env lock for the test.
pub fn setup(extra: &[(&str, &str)]) -> Env {
    let home = TempHome::short();
    let mut vars = vec![
        EnvVar::set("K2_APPS", "1"),
        // These tests run Apps on the stage-1 process engine: since 0.46.3
        // that is its own owner opt-in (default off).
        EnvVar::set("K2_APPS_PROCESS", "1"),
        EnvVar::set("K2_APPS_PROBE_EVERY_MS", "100"),
        EnvVar::set("K2_APPS_PROBE_TIMEOUT_MS", "1000"),
        EnvVar::set("K2_APPS_DEPLOY_TIMEOUT_SECS", "20"),
        EnvVar::set("K2_APPS_DRAIN_SECS", "2"),
        EnvVar::set("K2_APPS_STOP_GRACE_SECS", "2"),
        // Box admission (0.46.3) sizes the Apps' memory pool from this
        // machine's RAM; these tests fix it so a raise never depends on
        // the runner (admission has its own tests in apps::ownership_tests).
        EnvVar::set("K2_APPS_MEMORY_POOL", "64G"),
    ];
    for (k, v) in extra {
        vars.push(EnvVar::set(k, v));
    }
    Env { home, _vars: vars }
}

// ── HTTP over loopback ───────────────────────────────────────────────

pub struct Resp {
    pub status: u16,
    pub body: String,
}

impl Resp {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("JSON ({e}): {:?}", self.body))
    }
    pub fn code(&self) -> String {
        self.json()["error"]["code"].as_str().unwrap_or_else(|| panic!("no error.code: {}", self.body)).to_string()
    }
}

pub fn req_blocking(port: u16, method: &str, pq: &str, body: Option<String>) -> Resp {
    req_blocking_with(port, method, pq, body, &[])
}

/// [`req_blocking`] with extra request headers, each a `(name, value)`.
pub fn req_blocking_with(port: u16, method: &str, pq: &str, body: Option<String>, headers: &[(String, String)]) -> Resp {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(120))).unwrap();
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    let raw = match body {
        Some(b) => format!(
            "{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{b}",
            b.len()
        ),
        None if method == "POST" => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{extra}Content-Length: 0\r\n\r\n"),
        None => format!("{method} {pq} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n{extra}\r\n"),
    };
    s.write_all(raw.as_bytes()).unwrap();
    let mut out = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match s.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            // A signal (a test's child exiting) interrupted the read: read on.
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => panic!("{method} {pq}: {e}"),
        }
    }
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|x| x.parse().ok())
        .unwrap_or_else(|| panic!("no status: {text:?}"));
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Resp { status, body }
}

pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

pub async fn post(port: u16, path: &str, token: &str, body: Value) -> Resp {
    let pq = format!("{path}?token={}", enc(token));
    tokio::task::spawn_blocking(move || req_blocking(port, "POST", &pq, Some(body.to_string()))).await.unwrap()
}

/// A POST the way the `k2` CLI sends it from a Codex tool call: the
/// credential as `Authorization: Bearer` and the conversation headers
/// (`X-K2-Conversation`, `X-K2-Thread`) the CLI adds from Codex's
/// `CODEX_SESSION_ID` and `CODEX_THREAD_ID`.
pub async fn post_as_codex(port: u16, path: &str, token: &str, body: Value, conversation: &str, thread: &str) -> Resp {
    let headers = vec![
        ("Authorization".to_string(), format!("Bearer {token}")),
        ("X-K2-Conversation".to_string(), conversation.to_string()),
        ("X-K2-Thread".to_string(), thread.to_string()),
    ];
    let path = path.to_string();
    tokio::task::spawn_blocking(move || req_blocking_with(port, "POST", &path, Some(body.to_string()), &headers)).await.unwrap()
}

pub async fn get(port: u16, path: &str, token: &str, query: &str) -> Resp {
    let pq = format!("{path}?token={}&{query}", enc(token));
    tokio::task::spawn_blocking(move || req_blocking(port, "GET", &pq, None)).await.unwrap()
}

// ── workspaces and passports ─────────────────────────────────────────

pub struct Ws {
    pub id: String,
    pub path: PathBuf,
    pub handle: String,
}

pub fn seed_ws(env: &Env, handle: &str) -> Ws {
    let path = env.path().join(format!("ws-{handle}"));
    std::fs::create_dir_all(&path).unwrap();
    let path = dunce::canonicalize(&path).unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, path.to_string_lossy()],
    )
    .unwrap();
    Ws { id, path, handle: handle.to_string() }
}

/// Turning an agent's switch on through a person's route takes the
/// person's confirm: the vault's `agent-access-on`, bound to `bound`
/// (`<workspace id>:<toggle>`, `<workspace id>:app_core:<core>`, a card's
/// request id, or `hire:<handle>:<toggle>`), stamped for `who` (`owner`,
/// `connect:<login>`). Minted right before the request (one use, 60 s).
/// Opens this test's vault (under the temp `$HOME`) when none is open.
pub fn confirm_on_as(bound: &str, who: &str) -> String {
    if k2_daemon::vault::get().is_err() {
        k2_daemon::vault::boot(&k2_core::paths::k2_home());
    }
    k2_daemon::vault::get().expect("vault open").confirm.mint("agent-access-on", Some(bound), who, "local-auth")
}

/// [`confirm_on_as`] for the owner token, for `<workspace id>:<toggle>`.
pub fn switch_confirm(ws_id: &str, toggle: &str) -> String {
    confirm_on_as(&format!("{ws_id}:{toggle}"), "owner")
}

/// "Build and run Apps" AND "Let this agent manage its Apps' users"
/// (0225): what an agent that sets up its own Apps and their users needs.
/// [`allow_build_only`] leaves the users switch off.
pub fn allow_manage(ws: &Ws, on: bool) {
    k2_core::workspace::settings::set_agents_can_manage_skin(&ws.path.to_string_lossy(), on).unwrap();
    k2_core::workspace::settings::set_agents_can_manage_app_users(&ws.id, on).unwrap();
}

/// "Build and run Apps" only: its Apps' users stay the owner's.
#[allow(dead_code)]
pub fn allow_build_only(ws: &Ws, on: bool) {
    k2_core::workspace::settings::set_agents_can_manage_skin(&ws.path.to_string_lossy(), on).unwrap();
    k2_core::workspace::settings::set_agents_can_manage_app_users(&ws.id, false).unwrap();
}

/// A harness-session passport for `ws` (classified as an agent).
pub fn passport(ws: &Ws) -> String {
    let sid = SessionId::new();
    k2_daemon::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal { workspace_uuid: ws.id.clone(), agent_address: "agent".into() },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

// ── App folders ──────────────────────────────────────────────────────

/// A python3 HTTP server App: `GET /` and `GET /healthz` answer 200 with
/// `tag`; `GET /slow` holds the connection open for `secs` then answers
/// (for drain tests); `GET /crash` exits the process; `GET /env` lists
/// the variable names, `GET /envval/<NAME>` one value (404 unset) and
/// `GET /secret/<file>` a file in `$K2_SECRETS_DIR` (404 absent). Needs python3 (the
/// published-service tests need it too); a missing python3 fails loudly.
pub const SERVER_PY: &str = r#"import http.server, os, sys, time, socketserver
TAG = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "tag.txt")).read().strip()
MODE = os.environ.get("K2_FIXTURE_MODE", "")
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        sys.stderr.write("req %s\n" % self.path); sys.stderr.flush()
    def do_GET(self):
        if self.path == "/crash":
            os._exit(3)
        if self.path.startswith("/slow"):
            time.sleep(float(self.path.split("=")[-1]) if "=" in self.path else 3)
        code = 200
        if self.path == "/env":
            body = ("\n".join(sorted(os.environ.keys())) + "\n").encode()
        elif self.path.startswith("/envval/"):
            name = self.path[len("/envval/"):]
            if name in os.environ:
                body = os.environ[name].encode()
            else:
                code, body = 404, b"unset"
        elif self.path.startswith("/secret/"):
            d = os.environ.get("K2_SECRETS_DIR", "")
            p = os.path.join(d, os.path.basename(self.path[len("/secret/"):]))
            if d and os.path.isfile(p):
                body = open(p, "rb").read()
            else:
                code, body = 404, b"absent"
        else:
            if TAG.startswith("sick") and self.path == "/healthz":
                code = 500
            body = (TAG + "\n").encode()
        self.send_response(code); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
class S(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True
    allow_reuse_address = True
print("fixture %s listening on %s" % (TAG, os.environ["PORT"]), flush=True)
S(("127.0.0.1", int(os.environ["PORT"])), H).serve_forever()
"#;

pub fn manifest(id: &str, version: &str) -> String {
    format!(
        r#"{{"schema":1,"kind":"app","id":"{id}","name":"{id}","version":"{version}",
"caps":["thread:read"],
"host":{{"mode":"cmd","start":["{py}","server.py"],"health":{{"path":"/healthz"}},"drainSecs":2}}}}"#,
        py = k2_core::test_env::PYTHON
    )
}

/// Write an App folder with `tag.txt = tag`.
pub fn app_folder(dir: &Path, id: &str, version: &str, tag: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("manifest.json"), manifest(id, version)).unwrap();
    std::fs::write(dir.join("server.py"), SERVER_PY).unwrap();
    std::fs::write(dir.join("tag.txt"), tag).unwrap();
    dunce::canonicalize(&dir).unwrap()
}

pub fn require_python3() {
    let ok = std::process::Command::new(k2_core::test_env::PYTHON).arg("-c").arg("print(1)").output().map(|o| o.status.success()).unwrap_or(false);
    assert!(ok, "{} is required for the App runtime tests", k2_core::test_env::PYTHON);
}

/// Plain HTTP GET to a loopback port; `None` when nothing answers.
pub fn http_get(port: u16, path: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect_timeout(&format!("127.0.0.1:{port}").parse().unwrap(), Duration::from_millis(500)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(30))).ok()?;
    s.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").as_bytes()).ok()?;
    let mut out = Vec::new();
    s.read_to_end(&mut out).ok()?;
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    let body = text.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default();
    Some((status, body))
}

pub async fn wait_until(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out waiting for {what}");
}
