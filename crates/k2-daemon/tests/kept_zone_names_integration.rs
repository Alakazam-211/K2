//! A server that kept its name in our other zone (a K5 server still at
//! `<label>.k2.dev`, a K2 build moved to k5.dev), headless: the real daemon
//! binary in a scratch HOME whose tunnel.json and stored names list
//! (`tunnel-names.json`) say the box is served in that zone, the control
//! plane down (the stored list is all it has, as at any boot before the
//! first relay refresh). In the zone the box is served in, and not in the
//! build's zone (which the box isn't served in):
//! - `/boot-status` names that host (`publicHost`);
//! - an App's own address (`GET /cli/app/domains`) is under it;
//! - the private-site swap (`POST /cli/publish/open {url}`) answers for a
//!   site's address there, its one-time link there too;
//! - Sew Voice takes a voice URL there (`POST /cli/sew/media/url`; Linux,
//!   where voice runs).
//!
//! A partner's brand holds its own zone's list and answers there.
//!
//! Spawn guards: scratch HOME, private XDG_RUNTIME_DIR, `SHELL=/bin/false`,
//! an empty agent shim dir, every control endpoint on a dead local port,
//! no real `~/.k2`.

#![cfg(unix)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rusqlite::Connection;

const SUB: &str = "keptbox";
const TOKEN: &str = "tok-kept-zone";
const DEAD: &str = "http://127.0.0.1:1";

/// The zone this box is served in: our other zone in our brands (k2.dev in
/// brand k5, k5.dev in brand k2); a partner's own box zone.
fn kept_zone() -> &'static str {
    if !k2_core::brand::IS_OURS {
        return k2_core::hosts::PRIMARY_ZONE;
    }
    k2_core::hosts::ZONES[..2].iter().copied().find(|z| *z != k2_core::hosts::ZONE).expect("our other zone")
}

/// The scratch HOME, removed when the test ends, a panic included. Made
/// before the daemon and so dropped after it (locals drop in reverse).
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Daemon {
    child: Child,
    home: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Daemon {
    fn k2(&self) -> PathBuf {
        k2_core::paths::home_in_use(&self.home)
    }
    fn port(&self) -> u16 {
        std::fs::read_to_string(self.k2().join("daemon.port")).unwrap().trim().parse().unwrap()
    }
    fn token(&self) -> String {
        std::fs::read_to_string(self.k2().join("daemon.token")).unwrap().trim().to_string()
    }
    fn log_tail(&self) -> String {
        let t = std::fs::read_to_string(self.home.join("daemon.log")).unwrap_or_default();
        let lines: Vec<&str> = t.lines().rev().take(60).collect();
        lines.into_iter().rev().collect::<Vec<_>>().join("\n")
    }
    /// `POST path?token=` with a JSON body: the status and the body.
    fn post_json(&self, path: &str, body: &serde_json::Value) -> (u16, serde_json::Value) {
        self.call("POST", path, &body.to_string())
    }

    /// `GET path` (`?` and the owner token added): the status and the body.
    fn get_json(&self, path_and_query: &str) -> (u16, serde_json::Value) {
        let (path, q) = path_and_query.split_once('?').unwrap_or((path_and_query, ""));
        let q = if q.is_empty() { String::new() } else { format!("&{q}") };
        self.call("GET", &format!("{path}?token={}{q}", self.token()), "")
    }

    fn call(&self, method: &str, target: &str, body: &str) -> (u16, serde_json::Value) {
        let path = target;
        let target = if method == "POST" { format!("{target}?token={}", self.token()) } else { target.to_string() };
        let mut s = TcpStream::connect(("127.0.0.1", self.port())).expect("connect daemon");
        s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
        write!(
            s,
            "{method} {target} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut raw = Vec::new();
        let _ = s.read_to_end(&mut raw);
        let text = String::from_utf8_lossy(&raw).to_string();
        let status = text.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        let json = text.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        let v = serde_json::from_str(json).unwrap_or_else(|e| panic!("{path}: not JSON ({e}): {text}\n{}", self.log_tail()));
        (status, v)
    }
}

fn get_status(port: u16, path: &str) -> u16 {
    let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else { return 0 };
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    if write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").is_err() {
        return 0;
    }
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    String::from_utf8_lossy(&raw).split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

fn wait_until(secs: u64, what: &str, log: impl Fn() -> String, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}\n--- daemon log ---\n{}", log());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn scratch() -> Scratch {
    let home = k2_core::test_env::short_tmp(format!("k2kz-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(k2_core::paths::home_in_use(&home)).unwrap();
    for d in ["run", "tmp", "agent-shim-empty"] {
        std::fs::create_dir_all(home.join(d)).unwrap();
    }
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(home.join("run"), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    Scratch(home)
}

/// tunnel.json (paired as [`SUB`], the tunnel off) and the stored names
/// list the control plane gave it: the box in `zone`, primary.
fn pair_with_names(home: &Path, zone: &str) {
    let k2 = k2_core::paths::home_in_use(home);
    std::fs::write(
        k2.join("tunnel.json"),
        serde_json::json!({ "server_addr": "127.0.0.1", "server_port": 1, "token": TOKEN, "subdomain": SUB, "auto_start": false, "e2e": false })
            .to_string(),
    )
    .unwrap();
    let store = serde_json::json!({
        "v": 1,
        "owner": k2_core::tunnel::unpair::token_fingerprint(TOKEN),
        "names": [{ "zone": zone, "fqdn": format!("{SUB}.{zone}"), "features": { "e2e": true } }],
        "primaryZone": zone,
        "namesVersion": 7,
        "namesStatus": "ok",
    });
    // The routing map the box last had (the one-time link is built on its
    // primary label).
    std::fs::write(k2.join("tunnel-routes.json"), serde_json::json!({ "primary": SUB, "targets": {} }).to_string()).unwrap();
    let path = k2.join("tunnel-names.json");
    std::fs::write(&path, store.to_string()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn boot(home: &Path) -> Daemon {
    let k2 = k2_core::paths::home_in_use(home);
    let log = std::fs::OpenOptions::new().create(true).append(true).open(home.join("daemon.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_k2-daemon"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", std::env::var("PATH").unwrap())
        .env("SHELL", "/bin/false")
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .env("TMPDIR", home.join("tmp"))
        .env("K2_TUNNEL_LEASE", "off")
        .env("K2_CONNECT_BASE", DEAD)
        .env("K2_RELAY_LIST_URL", DEAD)
        .env("K2_CERT_BROKER_URL", DEAD)
        .env("K2_TEST_AGENT_SHIM_DIR", home.join("agent-shim-empty"))
        .env("K2_HEARTBEAT_NO_SELF_HEAL", "1")
        .env("K2SO_WATCHDOG_DISABLED", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone().unwrap())
        .stderr(log)
        .spawn()
        .expect("spawn daemon");
    let d = Daemon { child, home: home.to_path_buf() };
    wait_until(60, "daemon.port + daemon.token", || d.log_tail(), || k2.join("daemon.port").exists() && k2.join("daemon.token").exists());
    let (port, token) = (d.port(), d.token());
    wait_until(60, "boot ready", || d.log_tail(), || get_status(port, &format!("/cli/daemon/handoff/status?token={token}")) == 200);
    d
}

/// A tunnelled site `label`, private.
fn private_site(home: &Path, label: &str) {
    let c = Connection::open(k2_core::paths::home_in_use(home).join("k2.db")).expect("open k2.db");
    c.busy_timeout(Duration::from_secs(10)).unwrap();
    c.execute("INSERT OR IGNORE INTO projects (id, name, path) VALUES ('p-kz', 'kz', '/tmp/p-kz')", []).unwrap();
    c.execute(
        "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('svc-kz', 'p-kz', ?1, 'true', '/tmp/p-kz', 1, 'tunnel', 'stopped')",
        [label],
    )
    .unwrap();
    k2_core::site_visibility::set_private(&c, label, "test").expect("private");
}

/// A tunnelled runtime App `app` (its service row and its App row).
fn runtime_app(home: &Path, app: &str) {
    let c = Connection::open(k2_core::paths::home_in_use(home).join("k2.db")).expect("open k2.db");
    c.busy_timeout(Duration::from_secs(10)).unwrap();
    c.execute("INSERT OR IGNORE INTO projects (id, name, path) VALUES ('p-kz', 'kz', '/tmp/p-kz')", []).unwrap();
    c.execute(
        "INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired) VALUES ('svc-app-kz', 'p-kz', ?1, 'true', '/tmp/p-kz', 2, 'tunnel', 'stopped')",
        [app],
    )
    .unwrap();
    k2_core::deploy::store::insert_app(
        &c,
        &k2_core::deploy::store::NewApp {
            app_id: app,
            service_id: "svc-app-kz",
            seed_id: None,
            owner_workspace: "p-kz",
            isolation: "process",
            memory_limit_bytes: None,
            front_port: 0,
            created_by: "test",
        },
    )
    .expect("the App row");
}

#[test]
fn brand_rule_the_box_answers_in_the_zone_it_is_served_in() {
    let home = scratch();
    let kept = kept_zone();
    let built = k2_core::hosts::ZONE;
    pair_with_names(&home.0, kept);
    let d = boot(&home.0);
    private_site(&home.0, "guide");
    runtime_app(&home.0, "hearth");

    // /boot-status names the host the box is served at.
    let (st, v) = d.get_json("/boot-status");
    assert_eq!(st, 200, "{v}\n{}", d.log_tail());
    assert_eq!(v["publicHost"], format!("{SUB}.{kept}"), "{v}");

    // An App's own address.
    let (st, v) = d.get_json("/cli/app/domains?app=hearth");
    assert_eq!(st, 200, "{v}\n{}", d.log_tail());
    assert_eq!(v["own"]["host"], format!("hearth.{SUB}.{kept}"), "the App's address is in {kept}: {v}");

    // The private-site swap, and its one-time link.
    let swap = |zone: &str| {
        let (st, v) = d.post_json("/cli/publish/open", &serde_json::json!({ "url": format!("https://guide.{SUB}.{zone}/start") }));
        assert_eq!(st, 200, "{zone}: {v}\n{}", d.log_tail());
        v
    };
    let v = swap(kept);
    assert_eq!(v["swap"], true, "the site's address in {kept}, the zone the box is served in: {v}\n{}", d.log_tail());
    let link = v["url"].as_str().expect("a one-time link");
    assert!(link.starts_with(&format!("https://guide.{SUB}.{kept}/")) && link.contains("open?code="), "the link is in {kept} too: {v}");
    if kept != built {
        let v = swap(built);
        assert_eq!(v["swap"], false, "the build's zone is not this box's: {v}");
    }

    // Sew Voice takes a voice URL on this box's own name (voice runs on
    // Linux; elsewhere the route says so before it reads the URL).
    let voice = |zone: &str| d.post_json("/cli/sew/media/url", &serde_json::json!({ "publicUrl": format!("wss://voice.{SUB}.{zone}") }));
    let (st, v) = voice(kept);
    if cfg!(target_os = "linux") {
        assert_eq!(st, 200, "a voice URL in {kept}: {v}\n{}", d.log_tail());
        assert_eq!(v["publicUrl"], format!("wss://voice.{SUB}.{kept}"), "{v}");
        if kept != built {
            let (st, v) = voice(built);
            assert_eq!((st, v["error"]["code"].as_str()), (400, Some("url_not_on_this_box")), "the build's zone: {v}");
        }
    } else {
        assert_eq!(st, 409, "voice is Linux only: {v}");
    }
}
