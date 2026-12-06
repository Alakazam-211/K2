//! Skin slice 1+2 — guest list + `k2skn_` passes + Thread rooms + grid 403.
//!
//! Driven through the real dispatcher (`k2_daemon::test_harness::start`).
//! Loud contracts (prd-skin-auth-v1 §8):
//!   1. Owner-tier mint (`owner_role_identity`); Admin/Member 403.
//!   2. Mint `thread:read` → GET `/cli/thread` 200; grid + bytes 403
//!      `{"error":"skin tokens cannot use the terminal"}`.
//!   3. Token without `thread:post` → POST `/cli/thread/post` 403.
//!   4. Revoke → next GET 401.
//!   5. Skin tokens are NOT `token_ok` (settings-class GET 403).
//!   6. POST-only mutations: GET twins 405.
//!   7. Nested label `skin` is reserved (400 loud).
//!   8. Overlay WS: thread:read accepted; chatterlog frames filtered.
//!
//! ISOLATION: `$HOME` is process-wide — every test serializes on `TEST_LOCK`
//! and redirects HOME to a fresh tempdir (`~/.k2/skin.db`).

use std::io::{Read, Write};
use std::net::TcpStream as StdTcpStream;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use futures_util::StreamExt;
use k2_core::db::schema::WorkspaceSession;
use k2_core::overlay::OverlayDoc;
use k2_core::session::SessionId;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use k2_daemon::canonical_session::canonical_key_for;
use k2_daemon::overlay_ws::{self, OverlayFrame};
use k2_daemon::session_token::{CredMode, HookPrincipal, Provider};
use k2_daemon::test_harness;
use k2_daemon::v2_session_map;
use rusqlite::params;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

const OWNER_TOKEN: &str = "owner-token-deadbeef-skin-slice12";
const TERMINAL_403: &str = r#"{"error":"skin tokens cannot use the terminal"}"#;

struct Resp {
    status: u16,
    body: String,
    headers: String,
}

fn http(port: u16, method: &str, path_and_query: &str, body: Option<&str>) -> Resp {
    http_host(port, method, path_and_query, body, "127.0.0.1")
}

fn http_host(
    port: u16,
    method: &str,
    path_and_query: &str,
    body: Option<&str>,
    host: &str,
) -> Resp {
    http_host_ex(port, method, path_and_query, body, host, "")
}

fn http_host_ex(
    port: u16,
    method: &str,
    path_and_query: &str,
    body: Option<&str>,
    host: &str,
    extra_headers: &str,
) -> Resp {
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .expect("set read timeout");
    let extra = if extra_headers.is_empty() {
        String::new()
    } else if extra_headers.ends_with("\r\n") {
        extra_headers.to_string()
    } else {
        format!("{extra_headers}\r\n")
    };
    let req = match body {
        Some(b) => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra}\r\n{b}",
            b.len()
        ),
        None => format!(
            "{method} {path_and_query} HTTP/1.1\r\nHost: {host}\r\n{extra}\r\n"
        ),
    };
    stream.write_all(req.as_bytes()).expect("write request");
    stream.flush().expect("flush");

    let mut raw: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some((status, body, complete)) = try_parse(&raw) {
            if complete {
                return Resp {
                    status,
                    body,
                    headers: headers_of(&raw),
                };
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            // A signal landed on this thread mid-read (EINTR; the in-process
            // daemon reaps children, soak load 2026-10-26): read again.
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::UnexpectedEof
                ) =>
            {
                break
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                if let Some((status, body, _)) = try_parse(&raw) {
                    return Resp {
                        status,
                        body,
                        headers: headers_of(&raw),
                    };
                }
                panic!("read timeout: {e:?} raw={}", String::from_utf8_lossy(&raw));
            }
            Err(e) => panic!("read response: {e:?}"),
        }
    }
    let text = String::from_utf8_lossy(&raw);
    let status = text
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_else(|| panic!("could not parse status from response: {text:?}"));
    let body = match text.split_once("\r\n\r\n") {
        Some((_h, b)) => b.to_string(),
        None => String::new(),
    };
    Resp {
        status,
        body,
        headers: headers_of(&raw),
    }
}

fn headers_of(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    text.split("\r\n\r\n").next().unwrap_or("").to_string()
}

fn header_value(headers: &str, name: &str) -> Option<String> {
    for line in headers.lines() {
        let Some(colon) = line.find(':') else {
            continue;
        };
        if line[..colon].eq_ignore_ascii_case(name) {
            return Some(line[colon + 1..].trim().to_string());
        }
    }
    None
}

fn try_parse(raw: &[u8]) -> Option<(u16, String, bool)> {
    let text = String::from_utf8_lossy(raw);
    let (headers, body) = text.split_once("\r\n\r\n")?;
    let status = headers
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())?;
    let content_len = headers.lines().find_map(|l| {
        l.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    });
    let complete = match content_len {
        Some(clen) => body.len() >= clen,
        None => true,
    };
    Some((status, body.to_string(), complete))
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// Temp `HOME` + agent shim for the duration of `f`. Restores env and
/// removes the dir on the way out — INCLUDING on panic (Drop guard), so a
/// failing assertion cannot leave `HOME` pointed at a deleted tempdir for
/// the next test in this binary.
///
/// Spawn guard (2026-09-12): a skin Thread post may wake the pinned Chat,
/// which spawns the workspace's `claude`. Before the guard that resolved
/// through the login-shell PATH to the REAL `~/.local/bin/claude`, which
/// under this fresh HOME ran first-start onboarding and opened a browser
/// OAuth login. `K2_TEST_AGENT_SHIM_DIR` makes the daemon resolve `claude`
/// ONLY to `<tmp>/shim/claude` (an `exec cat` script) and refuse anything
/// else while HOME is under the temp dir.
fn with_temp_home<F: FnOnce()>(f: F) {
    struct Restore {
        prev_home: Option<std::ffi::OsString>,
        prev_shim: Option<std::ffi::OsString>,
        tmp: std::path::PathBuf,
    }
    impl Drop for Restore {
        fn drop(&mut self) {
            match self.prev_home.take() {
                Some(p) => std::env::set_var("HOME", p),
                None => std::env::remove_var("HOME"),
            }
            match self.prev_shim.take() {
                Some(p) => std::env::set_var("K2_TEST_AGENT_SHIM_DIR", p),
                None => std::env::remove_var("K2_TEST_AGENT_SHIM_DIR"),
            }
            let _ = std::fs::remove_dir_all(&self.tmp);
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("k2-skin-it-{}-{}", std::process::id(), nanos));
    std::fs::create_dir_all(&tmp).expect("create temp HOME");
    let shim_dir = tmp.join("shim");
    std::fs::create_dir_all(&shim_dir).expect("create shim dir");
    let shim = shim_dir.join("claude");
    k2_core::test_env::write_executable(&shim, "#!/bin/sh\nexec cat\n");
    let _restore = Restore {
        prev_home: std::env::var_os("HOME"),
        prev_shim: std::env::var_os("K2_TEST_AGENT_SHIM_DIR"),
        tmp: tmp.clone(),
    };
    std::env::set_var("HOME", &tmp);
    std::env::set_var("K2_TEST_AGENT_SHIM_DIR", &shim_dir);
    f();
}

fn json(body: &str) -> serde_json::Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("body must be JSON ({e}): {body:?}"))
}

fn login(port: u16, username: &str, password: &str) -> String {
    let r = http(
        port,
        "POST",
        "/cli/auth/login",
        Some(&format!(
            r#"{{"username":"{username}","password":"{password}"}}"#
        )),
    );
    assert_eq!(r.status, 200, "login must succeed; body={}", r.body);
    json(&r.body)["token"]
        .as_str()
        .expect("login token")
        .to_string()
}

fn provision_role(port: u16, username: &str, password: &str, role: &str) -> String {
    let r = http(
        port,
        "POST",
        &format!("/cli/users/add?token={OWNER_TOKEN}"),
        Some(&format!(
            r#"{{"username":"{username}","password":"{password}","mustChangePassword":false}}"#
        )),
    );
    assert_eq!(r.status, 200, "users/add({username}); {}", r.body);
    if role != "member" {
        let r = http(
            port,
            "POST",
            &format!("/cli/users/set-role?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"username":"{username}","role":"{role}"}}"#)),
        );
        assert_eq!(r.status, 200, "set-role; {}", r.body);
    }
    login(port, username, password)
}

fn seed_thread_addr(handle: &str) -> (String, String) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let path = format!("/tmp/skin-it-{handle}-{id}");
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, path],
    )
    .expect("seed project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(
        &conn,
        &format!("ws-{conv}"),
        &id,
        None,
        Some(&conv),
        "claude",
        "system",
        "running",
    )
    .expect("pin");
    (id, conv)
}

/// A published service row (never started) in workspace `project_id`:
/// an App an agent of that workspace may add App users to.
fn seed_app(project_id: &str, name: &str) -> String {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let dir = std::env::temp_dir().join(format!("skin-it-app-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("app dir");
    k2_core::published_services::insert(&conn, project_id, name, "node s.mjs", &dir.to_string_lossy(), 47_301, "local", "stopped", "cmd", "")
        .expect("insert service")
        .id
}

fn seed_sidecar(project_id: &str, conv: &str, slug: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace_session_handles::allocate_ordinal(&conn, project_id, conv).expect("ordinal");
    conn.execute(
        "INSERT INTO chat_session_names (provider, session_id, custom_name, pinned, updated_at) \
         VALUES ('claude', ?1, ?2, 0, unixepoch()) \
         ON CONFLICT(provider, session_id) DO UPDATE SET custom_name = ?2",
        params![conv, slug],
    )
    .expect("name");
    conn.execute(
        "INSERT INTO workspace_tab_sessions \
         (project_id, pane_group_id, agent_name, session_id, command, last_seen_at) \
         VALUES (?1, ?2, ?3, ?4, 'claude', unixepoch()) \
         ON CONFLICT(project_id, pane_group_id) DO UPDATE SET session_id = excluded.session_id",
        params![
            project_id,
            format!("pane-{conv}"),
            format!("tab-pane-{conv}"),
            conv
        ],
    )
    .expect("tab");
}

fn assert_skin_room(r: &Resp) {
    assert_eq!(r.status, 403, "skin_room status; {}", r.body);
    let v = json(&r.body);
    assert_eq!(v["ok"], false, "{}", r.body);
    assert_eq!(v["error"]["code"], "skin_room", "{}", r.body);
    assert_eq!(
        v["error"]["hint"], "this pass cannot use that agent",
        "{}",
        r.body
    );
}

fn add_user(port: u16, username: &str) {
    let r = http(
        port,
        "POST",
        &format!("/cli/skin/users?token={OWNER_TOKEN}"),
        Some(&format!(r#"{{"username":"{username}"}}"#)),
    );
    assert_eq!(r.status, 200, "skin user add; {}", r.body);
}

fn mint(port: u16, name: &str, caps: &[&str], rooms: &[&str]) -> (String, String) {
    let caps_json = serde_json::to_string(&caps).unwrap();
    let rooms_json = serde_json::to_string(&rooms).unwrap();
    let r = http(
        port,
        "POST",
        &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
        Some(&format!(
            r#"{{"name":"{name}","caps":{caps_json},"rooms":{rooms_json}}}"#
        )),
    );
    assert_eq!(r.status, 200, "mint; {}", r.body);
    let v = json(&r.body);
    let token = v["token"].as_str().expect("token once").to_string();
    assert!(
        token.starts_with("k2skn_"),
        "prefix must be k2skn_, got {token}"
    );
    assert!(
        !token.starts_with("k2sk_"),
        "must never mint k2sk_: {token}"
    );
    (v["id"].as_str().expect("id").to_string(), token)
}

/// Workspace-agent passport — same registry mint as K2_HOOK_SCOPED spawn.
fn mint_scoped_hook() -> String {
    let sid = SessionId::new();
    k2_daemon::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal {
            workspace_uuid: "skin-it-ws".to_string(),
            agent_address: "skin-it-agent".to_string(),
        },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_slice12_thread_rooms_grid_403() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skinsales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        add_user(port, "guest");

        let (_id, read_tok) = mint(port, "guest-read", &["thread:read"], &[&handle]);

        let get = http(
            port,
            "GET",
            &format!("/cli/thread?token={read_tok}&addr={handle}"),
            None,
        );
        assert_eq!(get.status, 200, "thread:read GET thread; {}", get.body);
        let snap = json(&get.body);
        assert_eq!(snap["ok"], true, "{snap}");
        assert_eq!(snap["collection"], "thread");

        let grid = http(
            port,
            "GET",
            &format!("/cli/sessions/grid?token={read_tok}&session=nope"),
            None,
        );
        assert_eq!(grid.status, 403, "grid must 403; {}", grid.body);
        assert_eq!(
            grid.body.trim(),
            TERMINAL_403,
            "grid 403 body is pinned: {}",
            grid.body
        );

        let bytes = http(
            port,
            "GET",
            &format!("/cli/sessions/bytes?token={read_tok}&session=nope"),
            None,
        );
        assert_eq!(bytes.status, 403, "bytes must 403; {}", bytes.body);
        assert_eq!(bytes.body.trim(), TERMINAL_403);

        let post = http(
            port,
            "POST",
            &format!("/cli/thread/post?token={read_tok}"),
            Some(&format!(r#"{{"addr":"{handle}","text":"nope"}}"#)),
        );
        assert_eq!(post.status, 403, "no thread:post; {}", post.body);
        assert!(
            post.body.contains("thread:post"),
            "missing-cap must name thread:post: {}",
            post.body
        );

        let (_pid, post_tok) = mint(
            port,
            "guest-post",
            &["thread:read", "thread:post"],
            &[&handle],
        );
        let posted = http(
            port,
            "POST",
            &format!("/cli/thread/post?token={post_tok}"),
            Some(&format!(r#"{{"addr":"{handle}","text":"hello-skin"}}"#)),
        );
        assert_eq!(posted.status, 200, "thread:post; {}", posted.body);

        let chatter = http(
            port,
            "GET",
            &format!("/cli/chatterlog?token={read_tok}"),
            None,
        );
        assert_eq!(chatter.status, 403, "chatterlog; {}", chatter.body);

        let whoami = http(port, "GET", &format!("/cli/whoami?token={read_tok}"), None);
        assert_eq!(
            whoami.status, 403,
            "skin must not be token_ok; {}",
            whoami.body
        );

        let owner_get = http(
            port,
            "GET",
            &format!("/cli/thread?token={OWNER_TOKEN}&addr={handle}"),
            None,
        );
        assert_eq!(
            owner_get.status, 200,
            "owner still reads thread; {}",
            owner_get.body
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_revoke_is_401_and_mutations_are_post_only() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skinrev{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        add_user(port, "revokee");
        let (id, tok) = mint(port, "revokee", &["thread:read"], &[&handle]);

        let ok = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={handle}"),
            None,
        );
        assert_eq!(ok.status, 200, "{}", ok.body);

        let rev = http(
            port,
            "POST",
            &format!("/cli/skin-tokens/revoke?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"id":"{id}"}}"#)),
        );
        assert_eq!(rev.status, 200, "{}", rev.body);

        let gone = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={handle}"),
            None,
        );
        assert_eq!(gone.status, 401, "revoked GET must 401; {}", gone.body);
        assert!(
            gone.body.contains("invalid or revoked skin token"),
            "{}",
            gone.body
        );

        let get_revoke = http(
            port,
            "GET",
            &format!("/cli/skin-tokens/revoke?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(get_revoke.status, 405, "GET revoke; {}", get_revoke.body);

        let get_remove = http(
            port,
            "GET",
            &format!("/cli/skin/users/remove?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(get_remove.status, 405, "GET remove; {}", get_remove.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_mint_is_owner_tier_admin_member_403() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        add_user(port, "stay");
        let handle = format!("skinown{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        let admin = provision_role(port, "skinadmin", "hunter2-strong-1", "admin");
        let member = provision_role(port, "skinmember", "hunter2-strong-2", "member");

        for (tok, who) in [(&admin, "admin"), (&member, "member")] {
            let r = http(
                port,
                "POST",
                &format!("/cli/skin-tokens?token={tok}"),
                Some(r#"{"name":"stay","caps":["thread:read"]}"#),
            );
            assert_eq!(r.status, 403, "{who} must not mint; {}", r.body);
            let list = http(port, "GET", &format!("/cli/skin-tokens?token={tok}"), None);
            assert_eq!(list.status, 403, "{who} list; {}", list.body);
        }

        let owner_role = provision_role(port, "skinowner", "hunter2-strong-3", "owner");
        let r = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={owner_role}"),
            Some(&format!(
                r#"{{"name":"stay","caps":["thread:read"],"rooms":["{handle}"]}}"#
            )),
        );
        assert_eq!(r.status, 200, "Owner-ROLE may mint; {}", r.body);
        let minted = json(&r.body);
        let raw = minted["token"].as_str().expect("token");
        assert!(raw.starts_with("k2skn_"));
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_workspace_agent_hook_can_list_but_not_mint() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        add_user(port, "guest");
        let handle = format!("skinhook{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        let (_id, raw_secret) = mint(port, "guest", &["thread:read"], &[&handle]);
        let hook = mint_scoped_hook();

        let users = http(port, "GET", &format!("/cli/skin/users?token={hook}"), None);
        assert_eq!(
            users.status, 200,
            "workspace-agent hook GET users; {}",
            users.body
        );
        let u = json(&users.body);
        assert!(u["users"].is_array(), "{}", users.body);
        assert!(
            !users.body.contains("Invalid or missing auth token"),
            "{}",
            users.body
        );

        let tokens = http(port, "GET", &format!("/cli/skin-tokens?token={hook}"), None);
        assert_eq!(
            tokens.status, 200,
            "workspace-agent hook GET tokens; {}",
            tokens.body
        );
        let t = json(&tokens.body);
        let list = t["tokens"].as_array().expect("tokens array");
        assert!(!list.is_empty(), "{}", tokens.body);
        for row in list {
            assert!(
                row.get("token").is_none(),
                "list must not return raw secret: {row}"
            );
            let prefix = row["prefix"].as_str().unwrap_or("");
            assert!(
                prefix.starts_with("k2skn_"),
                "prefix is the public stub: {prefix}"
            );
        }
        assert!(
            !tokens.body.contains(&raw_secret),
            "list must not echo the raw k2skn_ secret"
        );

        let mint_denied = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={hook}"),
            Some(r#"{"name":"guest","caps":["thread:read"]}"#),
        );
        assert_eq!(
            mint_denied.status, 403,
            "hook must not mint; {}",
            mint_denied.body
        );
        assert!(
            mint_denied.body.contains("owner_only"),
            "valid hook on mutation must teach owner_only: {}",
            mint_denied.body
        );
        assert!(
            !mint_denied.body.contains("Invalid or missing auth token"),
            "must not look like a broken passport: {}",
            mint_denied.body
        );

        let add_denied = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook}"),
            Some(r#"{"username":"intruder"}"#),
        );
        assert_eq!(add_denied.status, 403, "{}", add_denied.body);
        // 0.46.4: App users are "Let this agent manage its Apps' users".
        assert!(
            add_denied.body.contains("app_users_off"),
            "{}",
            add_denied.body
        );

        let door = http(
            port,
            "GET",
            &format!("/cli/skin/front-door?token={hook}"),
            None,
        );
        assert_eq!(
            door.status, 403,
            "front-door stays owner-only; {}",
            door.body
        );
        assert!(
            door.body.contains("owner_only"),
            "valid hook on GET front-door must teach owner_only: {}",
            door.body
        );

        let missing = http(port, "GET", "/cli/skin/users", None);
        assert_eq!(missing.status, 403, "{}", missing.body);
        assert!(
            missing.body.contains("Invalid or missing auth token"),
            "missing credential stays classic forbidden: {}",
            missing.body
        );
        assert!(!missing.body.contains("owner_only"));
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reserved_nested_label_skin_is_400_loud() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let db = k2_core::db::shared();
        let conn = db.lock();
        let pid = uuid::Uuid::new_v4().to_string();
        conn.execute(
                "INSERT INTO projects (id, name, path, handle) VALUES (?1, 'skinws', '/tmp/skin-rsv', 'skinws')",
                params![pid],
            )
            .expect("project");
        drop(conn);

        let r = http(
            port,
            "POST",
            &format!("/cli/tunnel/subdomains/claim?token={OWNER_TOKEN}&label=skin&project={pid}"),
            Some(""),
        );
        assert_eq!(r.status, 400, "reserved skin; {}", r.body);
        assert!(
            r.body.contains("reserved_label"),
            "must fail loud: {}",
            r.body
        );
        assert!(
            r.body.contains("Pick another nested label")
                || r.body.contains("k2 study apps")
                || r.body.contains("k2 study skins"),
            "must point at another label, not a Caddy hostname: {}",
            r.body
        );
        assert!(
            !r.body.contains("38472"),
            "must not teach 38472 as a publish target: {}",
            r.body
        );

        let err = k2_core::published_services::normalize_name("skin").unwrap_err();
        assert!(err.contains("reserved_label"), "{err}");
    });
}

/// `meet` / `chat` (Sew box doors): a NEW claim on either claim route is a
/// loud 400, with or without `transfer`, any case. Near misses stay
/// claimable.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reserved_nested_labels_meet_and_chat_are_400_loud() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let db = k2_core::db::shared();
        let conn = db.lock();
        let pid = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, 'sewws', '/tmp/sew-rsv', 'sewws')",
            params![pid],
        )
        .expect("project");
        drop(conn);

        // The product's own text: the brand's name, then the door's host as
        // k2-core's RESERVED_NESTED_LABELS spells it.
        let meet = format!("{} Meet (meet.<box>.k2.dev)", k2_core::brand::PRODUCT_NAME);
        let chat = format!("{} chat (chat.<box>.k2.dev)", k2_core::brand::PRODUCT_NAME);
        for (label, purpose) in [("meet", meet.as_str()), ("chat", chat.as_str()), ("MEET", meet.as_str()), ("Chat", chat.as_str())] {
            for route in ["/cli/tunnel/subdomains/claim", "/cli/publish/subdomain/claim"] {
                for extra in ["", "&transfer=1", "&check=1"] {
                    let r = http(
                        port,
                        "POST",
                        &format!("{route}?token={OWNER_TOKEN}&label={label}&project={pid}{extra}"),
                        Some(""),
                    );
                    assert_eq!(r.status, 400, "{route} {label}{extra}; {}", r.body);
                    assert!(
                        r.body.contains("reserved_label"),
                        "{route} {label}{extra} must fail loud: {}",
                        r.body
                    );
                    assert!(
                        r.body.contains(purpose) && r.body.contains("Pick another nested label"),
                        "{route} {label}{extra} must name the door: {}",
                        r.body
                    );
                }
                // GET stays 405 on the mutating claim route.
                if route == "/cli/publish/subdomain/claim" {
                    let g = http(
                        port,
                        "GET",
                        &format!("{route}?token={OWNER_TOKEN}&label={label}&project={pid}"),
                        None,
                    );
                    assert_eq!(g.status, 405, "{route} GET; {}", g.body);
                }
            }
        }
        // Nothing was written for a refused label.
        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            for label in ["meet", "chat"] {
                let owner = k2_core::db::schema::SubdomainWorkspace::owner_of(&conn, label)
                    .expect("owner_of");
                assert_eq!(owner, None, "{label} must not be attributed");
            }
        }

        // The ownership check before a REMOVE (`k2 publish subdomain rm`)
        // still answers for an old meet/chat label; it writes nothing.
        // `skin` keeps its strict 400 (the CLI never asks for it).
        for label in ["meet", "chat"] {
            let r = http(
                port,
                "POST",
                &format!(
                    "/cli/publish/subdomain/claim?token={OWNER_TOKEN}&label={label}&project={pid}&check=1&release=1"
                ),
                Some(""),
            );
            assert_eq!(r.status, 200, "release check {label}; {}", r.body);
            let db = k2_core::db::shared();
            let conn = db.lock();
            let owner = k2_core::db::schema::SubdomainWorkspace::owner_of(&conn, label)
                .expect("owner_of");
            assert_eq!(owner, None, "a release check must not claim {label}");
        }
        let skin_release = http(
            port,
            "POST",
            &format!(
                "/cli/publish/subdomain/claim?token={OWNER_TOKEN}&label=skin&project={pid}&check=1&release=1"
            ),
            Some(""),
        );
        assert_eq!(skin_release.status, 400, "{}", skin_release.body);
        // `release` without `check` is still a claim: refused.
        let sneaky = http(
            port,
            "POST",
            &format!(
                "/cli/publish/subdomain/claim?token={OWNER_TOKEN}&label=chat&project={pid}&release=1"
            ),
            Some(""),
        );
        assert_eq!(sneaky.status, 400, "{}", sneaky.body);
        assert!(sneaky.body.contains("reserved_label"), "{}", sneaky.body);

        for label in ["meeting", "chats"] {
            let r = http(
                port,
                "POST",
                &format!(
                    "/cli/tunnel/subdomains/claim?token={OWNER_TOKEN}&label={label}&project={pid}"
                ),
                Some(""),
            );
            assert_eq!(r.status, 200, "{label} is an ordinary label; {}", r.body);
        }

        for label in ["meet", "chat"] {
            let err = k2_core::published_services::normalize_name(label).unwrap_err();
            assert!(err.contains("reserved_label"), "{err}");
        }
    });
}

/// A `chat` label this workspace already held before the reservation can
/// be re-stamped (idempotent) and released; another workspace still
/// cannot take it, not even by transfer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preexisting_chat_label_attribution_keeps_working() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let db = k2_core::db::shared();
        let conn = db.lock();
        let ours = uuid::Uuid::new_v4().to_string();
        let other = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, 'oldchat', '/tmp/old-chat', 'oldchat')",
            params![ours],
        )
        .expect("project");
        conn.execute(
            "INSERT INTO projects (id, name, path, handle) VALUES (?1, 'otherws', '/tmp/other-chat', 'otherws')",
            params![other],
        )
        .expect("project");
        // Written before `chat` was reserved.
        conn.execute(
            "INSERT INTO subdomain_workspaces (label, project_id) VALUES ('chat', ?1)",
            params![ours],
        )
        .expect("old attribution");
        drop(conn);

        let restamp = http(
            port,
            "POST",
            &format!("/cli/publish/subdomain/claim?token={OWNER_TOKEN}&label=chat&project={ours}"),
            Some(""),
        );
        assert_eq!(restamp.status, 200, "same-workspace re-stamp; {}", restamp.body);

        let take = http(
            port,
            "POST",
            &format!(
                "/cli/publish/subdomain/claim?token={OWNER_TOKEN}&label=chat&project={other}&transfer=1"
            ),
            Some(""),
        );
        assert_eq!(take.status, 400, "transfer of a reserved label; {}", take.body);
        assert!(take.body.contains("reserved_label"), "{}", take.body);

        let release = http(
            port,
            "POST",
            &format!("/cli/publish/subdomain/unclaim?token={OWNER_TOKEN}&label=chat&project={ours}"),
            Some(""),
        );
        assert_eq!(release.status, 200, "unclaim of the old label; {}", release.body);
        let db = k2_core::db::shared();
        let conn = db.lock();
        let owner =
            k2_core::db::schema::SubdomainWorkspace::owner_of(&conn, "chat").expect("owner_of");
        assert_eq!(owner, None, "unclaim removed the old attribution");
        drop(conn);

        // Once released it is a NEW claim again: refused.
        let again = http(
            port,
            "POST",
            &format!("/cli/publish/subdomain/claim?token={OWNER_TOKEN}&label=chat&project={ours}"),
            Some(""),
        );
        assert_eq!(again.status, 400, "{}", again.body);
        assert!(again.body.contains("reserved_label"), "{}", again.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_front_door_persists_connect_url_from_tunnel() {
    let _g = lock();
    with_temp_home(|| {
        let mut cfg = k2_core::tunnel::config::TunnelConfig::default();
        cfg.subdomain = "rosson".into();
        k2_core::tunnel::config::save(&cfg).expect("save tunnel.json");

        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let set = http(
            port,
            "POST",
            &format!("/cli/skin/front-door?token={OWNER_TOKEN}"),
            Some(r#"{"mode":"connect","apply":false}"#),
        );
        // A fresh box: its name under the build's box zone.
        let skin_url = format!("https://skin.rosson{}", k2_core::hosts::ZONE_SUFFIX);
        assert_eq!(set.status, 200, "{}", set.body);
        let v = json(&set.body);
        assert_eq!(v["mode"], "connect");
        assert_eq!(v["url"], skin_url);
        assert_eq!(v["connectUrl"], skin_url);
        assert_eq!(v["listen"], "127.0.0.1:38472");
        assert_eq!(v["nested"]["label"], "skin");
        assert_eq!(v["applied"], false);

        let get = http(
            port,
            "GET",
            &format!("/cli/skin/front-door?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(get.status, 200, "{}", get.body);
        let g = json(&get.body);
        assert_eq!(g["url"], skin_url);
        assert_eq!(g["connectUrl"], skin_url);
        assert!(g.get("caddy").is_some(), "{}", get.body);

        let direct = http(
            port,
            "POST",
            &format!("/cli/skin/front-door?token={OWNER_TOKEN}"),
            Some(r#"{"mode":"direct","url":"https://skin.app.com","hint":"Caddy","apply":false}"#),
        );
        assert_eq!(direct.status, 200, "{}", direct.body);
        assert_eq!(json(&direct.body)["mode"], "direct");
        assert_eq!(json(&direct.body)["url"], "https://skin.app.com");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_front_door_apply_without_caddy_is_400() {
    let _g = lock();
    with_temp_home(|| {
        let prev_path = std::env::var_os("PATH");
        std::env::set_var("PATH", "");
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let r = http(
            port,
            "POST",
            &format!("/cli/skin/front-door?token={OWNER_TOKEN}"),
            Some(r#"{"mode":"connect"}"#),
        );
        match prev_path {
            Some(p) => std::env::set_var("PATH", p),
            None => std::env::remove_var("PATH"),
        }
        assert_eq!(r.status, 400, "apply without caddy must 400; {}", r.body);
        assert!(
            r.body.contains("caddy_missing"),
            "must name caddy_missing: {}",
            r.body
        );
        assert!(
            r.body.contains("brew install caddy") || r.body.contains("apt install"),
            "must teach install: {}",
            r.body
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_hydra_get_owner_status_and_post_off_not_running() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let missing = http(port, "GET", "/cli/skin/hydra", None);
        assert_eq!(missing.status, 403, "{}", missing.body);

        let get = http(
            port,
            "GET",
            &format!("/cli/skin/hydra?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(get.status, 200, "{}", get.body);
        let v = json(&get.body);
        assert_eq!(v["supported"], cfg!(target_os = "linux"), "{}", get.body);
        assert_eq!(v["enabled"], false, "{}", get.body);
        assert_eq!(v["running"], false, "{}", get.body);
        assert!(v.get("publicUrl").is_some(), "{}", get.body);
        assert!(v.get("adminUrl").is_some(), "{}", get.body);
        assert!(
            v.get("hint").and_then(|h| h.as_str()).is_some(),
            "{}",
            get.body
        );
        if !cfg!(target_os = "linux") {
            assert!(
                v["hint"].as_str().unwrap_or("").contains("LINUX"),
                "Mac banner: {}",
                get.body
            );
        }

        let off = http(
            port,
            "POST",
            &format!("/cli/skin/hydra?token={OWNER_TOKEN}"),
            Some(r#"{"enabled":false,"apply":true}"#),
        );
        assert_eq!(off.status, 200, "{}", off.body);
        let o = json(&off.body);
        assert_eq!(o["enabled"], false, "{}", off.body);
        assert_eq!(o["running"], false, "{}", off.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_host_belt_403s_grid_login_v1_not_thread() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skindoor{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        add_user(port, "guest");
        let (_id, tok) = mint(port, "guest", &["thread:read"], &[&handle]);
        let skin_host = "skin.rosson.k2.dev";

        let grid = http_host(
            port,
            "GET",
            &format!("/cli/sessions/grid?token={OWNER_TOKEN}&session=nope"),
            None,
            skin_host,
        );
        assert_eq!(
            grid.status, 403,
            "skin Host + owner token grid; {}",
            grid.body
        );
        assert!(
            grid.body
                .contains("skin front door does not proxy this path"),
            "{}",
            grid.body
        );

        let bytes = http_host(
            port,
            "GET",
            &format!("/cli/sessions/bytes?token={OWNER_TOKEN}&session=nope"),
            None,
            skin_host,
        );
        assert_eq!(bytes.status, 403, "skin Host + bytes; {}", bytes.body);

        let login = http_host(
            port,
            "POST",
            "/cli/auth/login",
            Some(r#"{"username":"x","password":"y"}"#),
            skin_host,
        );
        assert_eq!(login.status, 403, "skin Host + login; {}", login.body);

        let v1 = http_host(
            port,
            "GET",
            &format!("/v1/ping?token={OWNER_TOKEN}"),
            None,
            skin_host,
        );
        assert_eq!(v1.status, 403, "skin Host + /v1; {}", v1.body);

        // 0.44.4: terminal/write is POST-only; the skin Host belt still
        // refuses the POST.
        let term = http_host(
            port,
            "POST",
            &format!("/cli/terminal/write?token={OWNER_TOKEN}&id=nope"),
            Some(""),
            skin_host,
        );
        assert_eq!(term.status, 403, "skin Host + terminal; {}", term.body);

        let thread = http_host(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={handle}"),
            None,
            skin_host,
        );
        assert_eq!(
            thread.status, 200,
            "skin Host must still allow thread: {}",
            thread.body
        );

        assert!(
            k2_daemon::skin_routes::skin_host_forbidden("/cli/thread").is_none(),
            "Host belt must not 403 /cli/thread"
        );
        assert!(
            k2_daemon::skin_routes::skin_host_forbidden("/cli/overlay/events").is_none(),
            "Host belt must not 403 overlay"
        );
        assert!(
            k2_daemon::skin_routes::skin_host_forbidden("/cli/terminal/write").is_some(),
            "Host belt must 403 terminal write"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlay_ws_accepts_skin_read_and_filters_chatterlog() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        add_user(port, "wsguest");
        let handle = format!("skinws{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (_project_id, conv) = seed_thread_addr(&handle);
        let (_id, tok) = mint(port, "wsguest", &["thread:read"], &[&handle]);

        futures_block(async {
            let url =
                format!("ws://127.0.0.1:{port}/cli/overlay/events?conversation={conv}&token={tok}");
            let (mut ws, _resp) = tokio_tungstenite::connect_async(&url)
                .await
                .expect("skin overlay WS must accept thread:read");

            tokio::time::sleep(Duration::from_millis(50)).await;

            overlay_ws::publish(OverlayFrame {
                rev: 0,
                collection: "chatterlog".into(),
                seq: 1,
                id: "clog".into(),
                doc: None,
                activity: None,
                conversation_id: None,
            });
            overlay_ws::publish(OverlayFrame {
                rev: 0,
                collection: "thread".into(),
                seq: 2,
                id: "tid".into(),
                doc: Some(OverlayDoc::text(
                    "tid".into(),
                    "k2".into(),
                    "guest".into(),
                    "hi".into(),
                    "thread",
                )),
                activity: None,
                conversation_id: Some(conv.clone()),
            });

            let received = timeout(Duration::from_secs(3), ws.next())
                .await
                .expect("timed out waiting for overlay frame")
                .expect("ws open")
                .expect("message Ok");
            let text = match received {
                Message::Text(t) => t,
                other => panic!("expected text, got {other:?}"),
            };
            let parsed: serde_json::Value = serde_json::from_str(&text).expect("frame JSON");
            assert_eq!(
                parsed["collection"], "thread",
                "skin WS must not see chatterlog; got {parsed}"
            );
            assert_eq!(parsed["id"], "tid");

            match timeout(Duration::from_millis(200), ws.next()).await {
                Err(_) => {}
                Ok(None) => {}
                Ok(Some(Ok(Message::Text(t)))) => {
                    panic!("skin WS must not receive chatterlog/extra frame: {t}")
                }
                Ok(Some(other)) => panic!("unexpected extra frame: {other:?}"),
            }
        });
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_mint_rooms_required_and_unknown_handle_400() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        add_user(port, "guest");
        let handle = format!("skinsales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);

        let leftover_user = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            Some(r#"{"username":"guest","caps":["thread:read"],"rooms":["x"]}"#),
        );
        assert_eq!(
            leftover_user.status, 400,
            "username in body; {}",
            leftover_user.body
        );
        assert!(
            leftover_user
                .body
                .contains("use name (platform label), not username"),
            "{}",
            leftover_user.body
        );

        let missing = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            Some(r#"{"name":"guest","caps":["thread:read"]}"#),
        );
        assert_eq!(missing.status, 400, "mint without rooms; {}", missing.body);
        assert!(
            missing
                .body
                .contains("rooms must include at least one workspace"),
            "{}",
            missing.body
        );

        let empty = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            Some(r#"{"name":"guest","caps":["thread:read"],"rooms":[]}"#),
        );
        assert_eq!(empty.status, 400, "mint empty rooms; {}", empty.body);

        let unknown = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            Some(r#"{"name":"guest","caps":["thread:read"],"rooms":["not-a-handle"]}"#),
        );
        assert_eq!(unknown.status, 400, "unknown handle; {}", unknown.body);
        assert!(
            unknown.body.contains("unknown workspace handle"),
            "{}",
            unknown.body
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_rooms_acl_http_ws_list_and_compose() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let sales = format!("sales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let other = format!("other{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, sales_pin) = seed_thread_addr(&sales);
        let (_other_id, _other_pin) = seed_thread_addr(&other);
        let sidecar_conv = uuid::Uuid::new_v4().to_string();
        seed_sidecar(&sales_id, &sidecar_conv, "reviewer");
        add_user(port, "guest");
        let (_id, tok) = mint(port, "guest", &["thread:read", "thread:post"], &[&sales]);

        let ok = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={sales}"),
            None,
        );
        assert_eq!(ok.status, 200, "sales handle; {}", ok.body);

        let pin_ok = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={sales_pin}"),
            None,
        );
        assert_eq!(pin_ok.status, 200, "pinned Chat uuid; {}", pin_ok.body);

        let deny_other = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={other}"),
            None,
        );
        assert_skin_room(&deny_other);
        assert!(
            !deny_other.body.contains(&other),
            "must not echo the other handle: {}",
            deny_other.body
        );

        let unknown = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr=no-such-agent"),
            None,
        );
        assert_skin_room(&unknown);

        let sidecar_addr = format!("{sales}/reviewer");
        let deny_sidecar = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={sidecar_addr}"),
            None,
        );
        assert_skin_room(&deny_sidecar);

        let deny_sidecar_uuid = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok}&addr={sidecar_conv}"),
            None,
        );
        assert_skin_room(&deny_sidecar_uuid);

        let posted = http(
            port,
            "POST",
            &format!("/cli/thread/post?token={tok}"),
            Some(&format!(r#"{{"addr":"{sales}","text":"hello-skin"}}"#)),
        );
        assert_eq!(posted.status, 200, "post sales; {}", posted.body);

        let post_other = http(
            port,
            "POST",
            &format!("/cli/thread/post?token={tok}"),
            Some(&format!(r#"{{"addr":"{other}","text":"nope"}}"#)),
        );
        assert_skin_room(&post_other);

        let compose = http(
            port,
            "POST",
            &format!("/cli/thread/post?token={tok}"),
            Some(&format!(
                r#"{{"addr":"{sales}","text":"pty","via":"compose"}}"#
            )),
        );
        assert_eq!(compose.status, 403, "via=compose; {}", compose.body);

        let grid = http(
            port,
            "GET",
            &format!("/cli/sessions/grid?token={tok}&session=nope"),
            None,
        );
        assert_eq!(grid.status, 403, "grid; {}", grid.body);
        assert_eq!(grid.body.trim(), TERMINAL_403);

        let chatter = http(port, "GET", &format!("/cli/chatterlog?token={tok}"), None);
        assert_eq!(chatter.status, 403, "chatter; {}", chatter.body);

        let agents = http(port, "GET", &format!("/cli/skin/agents?token={tok}"), None);
        assert_eq!(agents.status, 200, "{}", agents.body);
        let av = json(&agents.body);
        let list = av["agents"].as_array().expect("agents array");
        assert_eq!(list.len(), 1, "{}", agents.body);
        assert_eq!(list[0]["handle"], sales, "{}", agents.body);
        assert_eq!(list[0]["projectId"], sales_id, "{}", agents.body);
        let display_name = list[0]["displayName"].as_str().unwrap_or("");
        assert!(
            !display_name.is_empty(),
            "displayName must be a non-empty string: {}",
            agents.body
        );
        assert!(
            !agents.body.contains(&other),
            "list must not contain other handle: {}",
            agents.body
        );

        let owner_agents = http(
            port,
            "GET",
            &format!("/cli/skin/agents?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(
            owner_agents.status, 403,
            "owner agents; {}",
            owner_agents.body
        );

        let owner_other = http(
            port,
            "GET",
            &format!("/cli/thread?token={OWNER_TOKEN}&addr={other}"),
            None,
        );
        assert_eq!(
            owner_other.status, 200,
            "owner still reads other; {}",
            owner_other.body
        );

        // Skin Thread post may wake a PTY and restamp the pin. WS the live Chat.
        let live_pin = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            WorkspaceSession::get(&conn, &sales_id)
                .ok()
                .flatten()
                .and_then(|s| s.session_id)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| sales_pin.clone())
        };
        futures_block(async {
            let url = format!(
                "ws://127.0.0.1:{port}/cli/overlay/events?conversation={live_pin}&token={tok}"
            );
            let (_ws, resp) = tokio_tungstenite::connect_async(&url)
                .await
                .expect("pinned Chat WS must upgrade");
            assert_eq!(resp.status(), 101, "upgrade; {resp:?}");
        });

        let ws_other = http(
            port,
            "GET",
            &format!("/cli/overlay/events?conversation={sidecar_conv}&token={tok}"),
            None,
        );
        assert_eq!(ws_other.status, 403, "sidecar WS; {}", ws_other.body);
        assert_skin_room(&ws_other);

        let random = uuid::Uuid::new_v4().to_string();
        let ws_rand = http(
            port,
            "GET",
            &format!("/cli/overlay/events?conversation={random}&token={tok}"),
            None,
        );
        assert_eq!(ws_rand.status, 403, "random UUID WS; {}", ws_rand.body);
        assert_ne!(ws_rand.status, 101, "must not upgrade");

        let missing_conv = http(
            port,
            "GET",
            &format!("/cli/overlay/events?token={tok}"),
            None,
        );
        assert_eq!(
            missing_conv.status, 400,
            "missing conversation; {}",
            missing_conv.body
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_empty_rooms_dark_rename_delete_apply_hook() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let sales = format!("sales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let other = format!("other{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, sales_pin) = seed_thread_addr(&sales);
        seed_thread_addr(&other);
        add_user(port, "guest");
        let (id_a, tok_a) = mint(port, "guest-a", &["thread:read"], &[&sales]);
        let (id_b, tok_b) = mint(port, "guest-b", &["thread:read"], &[&sales]);

        let clear = http(
            port,
            "POST",
            &format!("/cli/skin-tokens/rooms?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"id":"{id_a}","rooms":[]}}"#)),
        );
        assert_eq!(clear.status, 200, "{}", clear.body);
        let dark = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok_a}&addr={sales}"),
            None,
        );
        assert_skin_room(&dark);
        let dark_ws = http(
            port,
            "GET",
            &format!("/cli/overlay/events?conversation={sales_pin}&token={tok_a}"),
            None,
        );
        assert_eq!(dark_ws.status, 403, "empty rooms WS; {}", dark_ws.body);
        assert_ne!(dark_ws.status, 101);
        assert_skin_room(&dark_ws);

        let path = format!("/tmp/skin-it-{sales}-{sales_id}");
        let new_handle = format!("renamed{}", &uuid::Uuid::new_v4().to_string()[..8]);
        k2_core::workspace::handle::set_workspace_handle(&path, &new_handle)
            .expect("rename handle");
        let renamed = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok_b}&addr={new_handle}"),
            None,
        );
        assert_eq!(renamed.status, 200, "rename still allows; {}", renamed.body);

        let apply = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"username":"guest","rooms":["{other}"],"applyTokens":true}}"#
            )),
        );
        assert_eq!(apply.status, 200, "{}", apply.body);
        let listed = http(
            port,
            "GET",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(listed.status, 200, "{}", listed.body);
        let listed_v = json(&listed.body);
        let tokens = listed_v["tokens"].as_array().expect("tokens");
        for row in tokens {
            if row["id"] == id_a {
                let handles = row["roomHandles"].as_array().expect("roomHandles");
                assert!(
                    handles.is_empty(),
                    "apply-tokens must not touch platform token a: {row}"
                );
            }
            if row["id"] == id_b {
                let handles = row["roomHandles"].as_array().expect("roomHandles");
                assert!(
                    handles.iter().any(|h| h == &new_handle || h == &sales),
                    "apply-tokens must not rewrite platform token b: {row}"
                );
                assert!(
                    !handles.iter().any(|h| h == &other),
                    "apply-tokens is sessions only: {row}"
                );
            }
        }

        add_user(port, "otherguest");
        let (id_c, tok_c) = mint(port, "other-c", &["thread:read"], &[&new_handle]);
        let (id_d, _tok_d) = mint(port, "other-d", &["thread:read"], &[&new_handle]);
        let no_apply = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"username":"otherguest","rooms":["{other}"]}}"#
            )),
        );
        assert_eq!(no_apply.status, 200, "{}", no_apply.body);
        let listed2 = http(
            port,
            "GET",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            None,
        );
        let listed2_v = json(&listed2.body);
        let tokens2 = listed2_v["tokens"].as_array().expect("tokens");
        let row_c = tokens2.iter().find(|t| t["id"] == id_c).expect("c");
        let row_d = tokens2.iter().find(|t| t["id"] == id_d).expect("d");
        let handles_c = row_c["roomHandles"].as_array().expect("c handles");
        let handles_d = row_d["roomHandles"].as_array().expect("d handles");
        assert!(
            handles_c.iter().any(|h| h == &new_handle),
            "without applyTokens key c stays renamed sales: {row_c}"
        );
        assert!(
            handles_d.iter().any(|h| h == &new_handle),
            "without applyTokens key d stays renamed sales: {row_d}"
        );

        let hook = mint_scoped_hook_for(&sales_id);
        let hook_sales = http(
            port,
            "GET",
            &format!("/cli/thread?token={hook}&addr={new_handle}"),
            None,
        );
        assert_eq!(
            hook_sales.status, 200,
            "hook same-workspace overlay; {}",
            hook_sales.body
        );

        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            conn.execute("DELETE FROM projects WHERE id = ?1", params![sales_id])
                .expect("delete workspace");
        }
        let gone = http(
            port,
            "GET",
            &format!("/cli/thread?token={tok_c}&addr={new_handle}"),
            None,
        );
        assert_skin_room(&gone);
        let agents = http(
            port,
            "GET",
            &format!("/cli/skin/agents?token={tok_c}"),
            None,
        );
        assert_eq!(agents.status, 200, "{}", agents.body);
        assert!(
            !agents.body.contains(&new_handle) && !agents.body.contains(&sales),
            "deleted workspace omitted: {}",
            agents.body
        );
    });
}

fn set_password(port: u16, username: &str, password: &str) {
    let r = http(
        port,
        "POST",
        &format!("/cli/skin/users/password?token={OWNER_TOKEN}"),
        Some(&format!(
            r#"{{"username":"{username}","password":"{password}"}}"#
        )),
    );
    assert_eq!(r.status, 200, "set password; {}", r.body);
    assert!(
        !r.body.contains("password_hash") && !r.body.contains("passwordHash"),
        "hash must not be on the wire: {}",
        r.body
    );
    // 0.46.6: the owner typed it, so the next sign-in would ask for a new
    // one; these tests want a guest who signs in, so the person keeps it.
    assert_eq!(json(&r.body)["passwordMustChange"], true, "{}", r.body);
    test_harness::guest_with_own_password(username, password);
}

fn set_email(port: u16, username: &str, email: &str) {
    let r = http(
        port,
        "POST",
        &format!("/cli/skin/users/email?token={OWNER_TOKEN}"),
        Some(&format!(r#"{{"username":"{username}","email":"{email}"}}"#)),
    );
    assert_eq!(r.status, 200, "set email; {}", r.body);
}

fn assert_forgot_miss(body: &str) {
    let v = json(body);
    assert_eq!(v["ok"], true, "{body}");
    let obj = v.as_object().expect("object");
    assert!(
        obj.keys().all(|k| k == "ok"),
        "miss must have no extra keys: {body}"
    );
}

fn cookie_get(port: u16, path: &str, host: &str, cookie: &str) -> Resp {
    http_host_ex(port, "GET", path, None, host, &format!("Cookie: {cookie}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_login_session_cookie_logout_and_host_fold() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skinlogin{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        add_user(port, "guest");
        let rooms = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"username":"guest","rooms":["{handle}"]}}"#)),
        );
        assert_eq!(rooms.status, 200, "default rooms; {}", rooms.body);
        set_password(port, "guest", "s3cret-horse");

        let get_login = http(port, "GET", "/cli/skin/login", None);
        assert_eq!(get_login.status, 405, "GET login; {}", get_login.body);
        assert!(
            get_login.body.contains("POST required"),
            "{}",
            get_login.body
        );

        let unknown = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"nope","password":"s3cret-horse"}"#),
        );
        let wrong = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"guest","password":"nope"}"#),
        );
        assert_eq!(unknown.status, 401, "{}", unknown.body);
        assert_eq!(wrong.status, 401, "{}", wrong.body);
        assert_eq!(
            unknown.body, wrong.body,
            "unknown and wrong password must be the same 401 body"
        );
        assert_eq!(
            unknown.body.trim(),
            r#"{"error":"invalid username or password"}"#
        );
        assert!(!unknown.body.contains("guest"));
        assert!(!unknown.body.contains("nope"));

        let ok = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"guest","password":"s3cret-horse"}"#),
        );
        assert_eq!(ok.status, 200, "{}", ok.body);
        let v = json(&ok.body);
        assert_eq!(v["ok"], true, "{}", ok.body);
        let token = v["token"].as_str().expect("token").to_string();
        assert!(token.starts_with("k2skn_"), "{token}");
        let caps = v["caps"].as_array().expect("caps");
        assert!(
            caps.iter().any(|c| c == "thread:read"),
            "unassigned login Thread-only; {}",
            ok.body
        );
        assert!(
            !caps.iter().any(|c| c == "files:read"),
            "unassigned must not silent-add files; {}",
            ok.body
        );
        assert!(v["role"].is_null(), "unassigned role is null; {}", ok.body);
        let listed_sessions = http(
            port,
            "GET",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(listed_sessions.status, 200, "{}", listed_sessions.body);
        let listed_v = json(&listed_sessions.body);
        let listed_arr = listed_v["tokens"].as_array().expect("tokens");
        assert!(
            listed_arr.is_empty(),
            "list is platform-only; must hide login session: {}",
            listed_sessions.body
        );
        assert!(!ok.body.contains("password_hash"));
        assert!(!ok.body.contains("passwordHash"));
        let set_cookie = header_value(&ok.headers, "set-cookie").expect("Set-Cookie");
        assert!(set_cookie.contains("k2_skin_session="), "{set_cookie}");
        assert!(set_cookie.contains("HttpOnly"), "{set_cookie}");
        assert!(set_cookie.contains("SameSite=Lax"), "{set_cookie}");
        assert!(!set_cookie.contains("SameSite=Strict"), "{set_cookie}");
        assert!(set_cookie.contains("Path=/"), "{set_cookie}");
        assert!(set_cookie.contains(&token), "{set_cookie}");

        let thread = cookie_get(
            port,
            &format!("/cli/thread?addr={handle}"),
            "skin.rosson.k2.dev",
            &format!("k2_skin_session={token}"),
        );
        assert_eq!(thread.status, 200, "skin.* cookie fold; {}", thread.body);

        k2_core::skin::set_front_door("direct", Some("https://skin.app.com"), None, None)
            .expect("direct door");
        let direct = cookie_get(
            port,
            &format!("/cli/thread?addr={handle}"),
            "skin.app.com",
            &format!("k2_skin_session={token}"),
        );
        assert_eq!(
            direct.status, 200,
            "Direct Host cookie fold; {}",
            direct.body
        );

        let operator = cookie_get(
            port,
            &format!("/cli/thread?addr={handle}"),
            "127.0.0.1",
            &format!("k2_skin_session={token}"),
        );
        assert_ne!(
            operator.status, 200,
            "operator Host must not fold skin cookie; {}",
            operator.body
        );

        let grid = cookie_get(
            port,
            "/cli/sessions/grid?session=nope",
            "skin.rosson.k2.dev",
            &format!("k2_skin_session={token}"),
        );
        assert_eq!(grid.status, 403, "grid; {}", grid.body);
        // Host belt 403s grid on `skin.*` before the token terminal check.
        assert!(
            grid.body
                .contains("skin front door does not proxy this path")
                || grid.body.trim() == TERMINAL_403,
            "grid 403; {}",
            grid.body
        );

        // 0.47.0 (E5): a cookie logout with no Origin is refused and
        // ends nothing; the page's own Origin signs out.
        let no_origin = http_host_ex(
            port,
            "POST",
            "/cli/skin/logout",
            Some("{}"),
            "skin.rosson.k2.dev",
            &format!("Cookie: k2_skin_session={token}"),
        );
        assert_eq!(no_origin.status, 403, "{}", no_origin.body);
        assert!(no_origin.body.contains("origin_refused"), "{}", no_origin.body);
        let logout = http_host_ex(
            port,
            "POST",
            "/cli/skin/logout",
            Some("{}"),
            "skin.rosson.k2.dev",
            &format!("Cookie: k2_skin_session={token}\r\nOrigin: https://skin.rosson.k2.dev"),
        );
        assert_eq!(logout.status, 200, "{}", logout.body);
        let clear = header_value(&logout.headers, "set-cookie").expect("clear cookie");
        assert!(clear.contains("Max-Age=0"), "{clear}");
        let dead = http(
            port,
            "GET",
            &format!("/cli/thread?token={token}&addr={handle}"),
            None,
        );
        assert_eq!(dead.status, 401, "revoked session; {}", dead.body);

        let (_id, static_tok) = mint(port, "guest", &["thread:read"], &[&handle]);
        let static_logout = http(
            port,
            "POST",
            &format!("/cli/skin/logout?token={static_tok}"),
            Some("{}"),
        );
        assert!(
            static_logout.status == 400 || static_logout.status == 403,
            "static logout; {}",
            static_logout.body
        );
        let still = http(
            port,
            "GET",
            &format!("/cli/thread?token={static_tok}&addr={handle}"),
            None,
        );
        assert_eq!(
            still.status, 200,
            "static key survives logout; {}",
            still.body
        );

        let session2 = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"guest","password":"s3cret-horse"}"#),
        );
        let session_tok = json(&session2.body)["token"]
            .as_str()
            .expect("session2")
            .to_string();
        set_password(port, "guest", "new-pass-word");
        let after_reset = http(
            port,
            "GET",
            &format!("/cli/thread?token={session_tok}&addr={handle}"),
            None,
        );
        assert_eq!(
            after_reset.status, 401,
            "password reset revokes sessions; {}",
            after_reset.body
        );
        let static_after = http(
            port,
            "GET",
            &format!("/cli/thread?token={static_tok}&addr={handle}"),
            None,
        );
        assert_eq!(
            static_after.status, 200,
            "static survives password reset; {}",
            static_after.body
        );

        let hook = mint_scoped_hook();
        let hook_pw = http(
            port,
            "POST",
            &format!("/cli/skin/users/password?token={hook}"),
            Some(r#"{"username":"guest","password":"x"}"#),
        );
        assert_eq!(hook_pw.status, 403, "agent passport; {}", hook_pw.body);
        assert!(hook_pw.body.contains("app_users_off"), "{}", hook_pw.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_login_empty_rooms_thread_403_connect_cookie_not_a_pass() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skindark{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        add_user(port, "emptyrooms");
        set_password(port, "emptyrooms", "s3cret-horse");
        // default_rooms stay []
        let ok = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"emptyrooms","password":"s3cret-horse"}"#),
        );
        assert_eq!(ok.status, 200, "{}", ok.body);
        let token = json(&ok.body)["token"].as_str().expect("token").to_string();
        let dark = http(
            port,
            "GET",
            &format!("/cli/thread?token={token}&addr={handle}"),
            None,
        );
        assert_skin_room(&dark);

        let connect_tok = provision_role(port, "opuser", "op-pass-word", "member");
        let connect_on_skin = cookie_get(
            port,
            &format!("/cli/thread?addr={handle}"),
            "skin.rosson.k2.dev",
            &format!("k2_session={connect_tok}"),
        );
        assert_ne!(
            connect_on_skin.status, 200,
            "Connect cookie is not a skin pass; {}",
            connect_on_skin.body
        );

        let skin_on_op = cookie_get(
            port,
            "/cli/auth/whoami",
            "127.0.0.1",
            &format!("k2_skin_session={token}"),
        );
        assert_ne!(
            skin_on_op.status, 200,
            "skin cookie is not Connect on operator Host; {}",
            skin_on_op.body
        );

        let caddy = k2_core::skin_door::render_caddyfile(&k2_core::skin_door::CaddyfileSpec {
            daemon_port: 18789,
            loopback_port: 38472,
            extra_listen: None,
            ui_port: Some(5173),
            skin_host: None,
            mail_host: None,
            bind_http80: false,
            front_port: None,
            proxy_protocol: false,
        });
        assert!(caddy.contains("handle /cli/skin/login"), "{caddy}");
        assert!(caddy.contains("/login*"), "{caddy}");
        assert!(caddy.contains("handle /cli/skin/logout"), "{caddy}");
        assert!(caddy.contains("handle /cli/skin/password/reset"), "{caddy}");
        assert!(caddy.contains("/reset*"), "{caddy}");
        assert!(
            !caddy.contains("/cli/skin/password/forgot"),
            "forgot stays off leftover Caddy: {caddy}"
        );
    });
}

fn mint_scoped_hook_for(workspace_uuid: &str) -> String {
    let sid = SessionId::new();
    k2_daemon::session_token::mint_session_token(
        &sid,
        &sid.to_string(),
        HookPrincipal {
            workspace_uuid: workspace_uuid.to_string(),
            agent_address: "skin-it-agent".to_string(),
        },
        CredMode::ApiKey,
        Provider::Anthropic,
    )
}

fn seed_files_workspace(handle: &str) -> (String, std::path::PathBuf) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let id = uuid::Uuid::new_v4().to_string();
    let dir = std::env::temp_dir().join(format!("k2-skin-fs-{handle}-{id}"));
    std::fs::create_dir_all(&dir).expect("mkdir workspace");
    std::fs::write(dir.join("README.md"), b"hello sales\n").expect("readme");
    let path = dunce::canonicalize(&dir)
        .unwrap_or(dir.clone())
        .to_string_lossy()
        .into_owned();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, handle, path],
    )
    .expect("seed files project");
    (id, dir)
}

fn assert_missing_cap(r: &Resp, cap: &str) {
    assert_eq!(r.status, 403, "missing cap status; {}", r.body);
    assert_ne!(r.status, 200, "must not be 200; {}", r.body);
    assert!(
        r.body.contains(cap),
        "403 body should name {cap}: {}",
        r.body
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_files_http_ws_rooms_and_jail() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let sales = format!("sales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let julie = format!("julie{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (_sales_id, sales_dir) = seed_files_workspace(&sales);
        let (_julie_id, julie_dir) = seed_files_workspace(&julie);
        add_user(port, "guest");

        let (_id, thread_tok) = mint(port, "guest-thread", &["thread:read"], &[&sales]);
        let thread_dir = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={thread_tok}&workspace={sales}&path=."),
            None,
        );
        assert_missing_cap(&thread_dir, "files:read");
        assert!(
            !thread_dir.body.contains("skin_room"),
            "thread-only must be missing cap, not skin_room: {}",
            thread_dir.body
        );

        let (_id, write_only) = mint(port, "guest-write", &["files:write"], &[&sales]);
        let write_only_dir = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={write_only}&workspace={sales}&path=."),
            None,
        );
        assert_missing_cap(&write_only_dir, "files:read");

        let (_id, read_tok) = mint(port, "guest-files", &["files:read"], &[&sales]);
        let ok = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={read_tok}&workspace={sales}&path=."),
            None,
        );
        assert_eq!(ok.status, 200, "files:read sales; {}", ok.body);
        let entries = json(&ok.body)
            .as_array()
            .unwrap_or_else(|| panic!("read-dir array; {}", ok.body))
            .clone();
        assert!(
            entries.iter().any(|e| e["name"] == "README.md"),
            "sales tree; {}",
            ok.body
        );
        for e in &entries {
            let p = e["path"].as_str().unwrap_or("");
            assert!(
                !p.starts_with('/'),
                "skin read-dir paths must be workspace-relative, got {p}; {}",
                ok.body
            );
        }

        let other = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={read_tok}&workspace={julie}&path=."),
            None,
        );
        assert_skin_room(&other);

        let unknown = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={read_tok}&workspace=not-a-handle&path=."),
            None,
        );
        assert_skin_room(&unknown);

        let jail = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={read_tok}&workspace={sales}&path=../"),
            None,
        );
        assert!(
            jail.status == 400 || jail.status == 403,
            "jail ../ status; {}",
            jail.body
        );
        assert_ne!(jail.status, 200);

        let abs = http(
            port,
            "GET",
            &format!("/cli/fs/read-file?token={read_tok}&workspace={sales}&path=/etc/passwd"),
            None,
        );
        assert!(
            abs.status == 400 || abs.status == 403,
            "jail abs; {}",
            abs.body
        );
        assert!(!abs.body.contains("root:"), "must never leak /etc/passwd");

        let readme = http(
            port,
            "GET",
            &format!("/cli/fs/read-file?token={read_tok}&workspace={sales}&path=README.md"),
            None,
        );
        assert_eq!(readme.status, 200, "{}", readme.body);
        let rv = json(&readme.body);
        assert!(
            rv["content"].as_str().unwrap_or("").contains("hello sales"),
            "{}",
            readme.body
        );

        let no_write = http(
            port,
            "POST",
            &format!("/cli/fs/write-file?token={read_tok}"),
            Some(&format!(
                r#"{{"workspace":"{sales}","path":"notes.md","content":"n"}}"#
            )),
        );
        assert_missing_cap(&no_write, "files:write");

        let (_id, rw_tok) = mint(port, "guest-rw", &["files:read", "files:write"], &[&sales]);

        let missing_ws = http(port, "GET", &format!("/cli/fs/events?token={rw_tok}"), None);
        assert_eq!(
            missing_ws.status, 400,
            "missing workspace; {}",
            missing_ws.body
        );

        let ws_wrong = http(
            port,
            "GET",
            &format!("/cli/fs/events?workspace={julie}&token={rw_tok}"),
            None,
        );
        assert_eq!(ws_wrong.status, 403, "wrong ws; {}", ws_wrong.body);
        assert_ne!(ws_wrong.status, 101);
        assert_skin_room(&ws_wrong);

        futures_block(async {
            let url =
                format!("ws://127.0.0.1:{port}/cli/fs/events?workspace={sales}&token={rw_tok}");
            let (mut ws, resp) = tokio_tungstenite::connect_async(&url)
                .await
                .expect("allowed files WS must upgrade");
            assert_eq!(resp.status(), 101, "upgrade; {resp:?}");
            tokio::time::sleep(Duration::from_millis(80)).await;

            let write_path = format!("/cli/fs/write-file?token={rw_tok}");
            let write_body =
                format!(r#"{{"workspace":"{sales}","path":"notes.md","content":"from-skin"}}"#);
            let wrote = tokio::task::spawn_blocking(move || {
                http(port, "POST", &write_path, Some(&write_body))
            })
            .await
            .expect("write join");
            assert_eq!(wrote.status, 200, "write; {}", wrote.body);
            let notes = sales_dir.join("notes.md");
            assert_eq!(
                std::fs::read_to_string(&notes).expect("notes on disk"),
                "from-skin"
            );
            assert!(
                !julie_dir.join("notes.md").exists(),
                "must not write julie's tree"
            );

            let frame = timeout(Duration::from_secs(3), ws.next())
                .await
                .expect("timed out waiting for fs_changed")
                .expect("ws closed")
                .expect("ws error");
            let Message::Text(text) = frame else {
                panic!("expected text frame, got {frame:?}");
            };
            let v: serde_json::Value =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("json {e}: {text}"));
            assert_eq!(v["kind"], "fs_changed", "{text}");
            assert_eq!(v["workspace"], sales, "{text}");
            let paths = v["paths"].as_array().expect("paths");
            assert!(
                paths.iter().any(|p| p.as_str() == Some("notes.md")),
                "relative notes.md; {text}"
            );
            assert!(
                !text.contains(julie_dir.to_string_lossy().as_ref()),
                "must not leak julie path: {text}"
            );
        });

        let owner_dir = http(
            port,
            "GET",
            &format!(
                "/cli/fs/read-dir?token={OWNER_TOKEN}&path={}",
                sales_dir.to_string_lossy()
            ),
            None,
        );
        assert_eq!(
            owner_dir.status, 200,
            "owner read-dir without workspace=; {}",
            owner_dir.body
        );

        let grid = http(
            port,
            "GET",
            &format!("/cli/sessions/grid?token={rw_tok}&session=nope"),
            None,
        );
        assert_eq!(grid.status, 403, "grid; {}", grid.body);
        assert_eq!(grid.body.trim(), TERMINAL_403);

        let events = http(
            port,
            "GET",
            &format!("/cli/sessions/events?token={rw_tok}"),
            None,
        );
        assert_eq!(events.status, 403, "sessions/events; {}", events.body);
        assert_ne!(events.status, 101);

        let info = http(port, "GET", &format!("/cli/fs/info?token={rw_tok}"), None);
        assert_eq!(info.status, 403, "fs/info; {}", info.body);

        let _ = std::fs::remove_dir_all(&sales_dir);
        let _ = std::fs::remove_dir_all(&julie_dir);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_roles_http_assign_snapshot_rewrite_and_connect_names() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let sales = format!("sales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (_sales_id, sales_dir) = seed_files_workspace(&sales);
        add_user(port, "bob");
        add_user(port, "cara");
        set_password(port, "bob", "s3cret-horse");
        set_password(port, "cara", "s3cret-horse");
        let rooms = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"username":"cara","rooms":["{sales}"]}}"#)),
        );
        assert_eq!(rooms.status, 200, "cara default rooms; {}", rooms.body);

        let username_body = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(r#"{"username":"dentist","rooms":[]}"#),
        );
        assert_eq!(username_body.status, 400, "{}", username_body.body);
        assert!(
            username_body
                .body
                .contains("use name (role label), not username"),
            "{}",
            username_body.body
        );

        for name in ["member", "admin", "owner", "viewer"] {
            let r = http(
                port,
                "POST",
                &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
                Some(&format!(r#"{{"name":"{name}","rooms":[]}}"#)),
            );
            assert_eq!(r.status, 400, "connect name {name}; {}", r.body);
            assert!(
                r.body.contains("Connect role names cannot be skin roles"),
                "{name} {}",
                r.body
            );
        }

        let leftover_cartesian = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"dentist","caps":["thread:read","thread:post","files:read"],"rooms":["{sales}"]}}"#
            )),
        );
        assert_eq!(
            leftover_cartesian.status, 400,
            "{}",
            leftover_cartesian.body
        );
        assert!(
            leftover_cartesian
                .body
                .contains("use roomAccess (per-room functions), not caps+rooms"),
            "{}",
            leftover_cartesian.body
        );

        let unknown_cap = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"xray","roomAccess":[{{"handle":"{sales}","caps":["wiki:write"]}}]}}"#
            )),
        );
        assert_eq!(unknown_cap.status, 400, "{}", unknown_cap.body);
        assert!(
            unknown_cap.body.contains("unknown capability"),
            "{}",
            unknown_cap.body
        );

        let created = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"dentist","roomAccess":[{{"handle":"{sales}","caps":["thread:read","thread:post","files:read"]}}]}}"#
            )),
        );
        assert_eq!(created.status, 200, "{}", created.body);
        let role = json(&created.body);
        assert_eq!(role["name"], "dentist", "{}", created.body);
        assert!(
            role["caps"]
                .as_array()
                .expect("caps")
                .iter()
                .any(|c| c == "files:read"),
            "{}",
            created.body
        );

        let dup = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(r#"{"name":"Dentist","rooms":[]}"#),
        );
        assert_eq!(dup.status, 400, "{}", dup.body);
        assert!(dup.body.contains("already exists"), "{}", dup.body);

        let get_roles = http(
            port,
            "GET",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(get_roles.status, 200, "{}", get_roles.body);
        let listed = json(&get_roles.body);
        assert_eq!(listed["roles"].as_array().expect("roles").len(), 1);

        let get_twin = http(port, "GET", "/cli/skin/roles/update", None);
        assert_eq!(get_twin.status, 405, "GET twin; {}", get_twin.body);

        let hook = mint_scoped_hook();
        let hook_list = http(port, "GET", &format!("/cli/skin/roles?token={hook}"), None);
        assert_eq!(hook_list.status, 200, "hook GET roles; {}", hook_list.body);
        let hook_post = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={hook}"),
            Some(r#"{"name":"other","rooms":[]}"#),
        );
        assert_eq!(hook_post.status, 403, "{}", hook_post.body);
        assert!(hook_post.body.contains("owner_only"), "{}", hook_post.body);

        let assign = http(
            port,
            "POST",
            &format!("/cli/skin/roles/assign?token={OWNER_TOKEN}"),
            Some(r#"{"username":"bob","role":"dentist"}"#),
        );
        assert_eq!(assign.status, 200, "{}", assign.body);
        let users = http(
            port,
            "GET",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            None,
        );
        let users_v = json(&users.body);
        let bob = users_v["users"]
            .as_array()
            .expect("users")
            .iter()
            .find(|u| u["username"] == "bob")
            .expect("bob");
        assert_eq!(bob["roleName"], "dentist", "{}", users.body);
        assert!(bob["roleId"].as_str().is_some(), "{}", users.body);

        let blocked_rooms = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"username":"bob","rooms":["{sales}"]}}"#)),
        );
        assert_eq!(blocked_rooms.status, 400, "{}", blocked_rooms.body);
        assert!(
            blocked_rooms
                .body
                .contains("guest 'bob' has role 'dentist'"),
            "{}",
            blocked_rooms.body
        );

        let login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"bob","password":"s3cret-horse"}"#),
        );
        assert_eq!(login.status, 200, "{}", login.body);
        let lv = json(&login.body);
        let sess = lv["token"].as_str().expect("token").to_string();
        assert_eq!(lv["role"], "dentist", "{}", login.body);
        let login_caps = lv["caps"].as_array().expect("caps");
        assert!(
            login_caps.iter().any(|c| c == "files:read"),
            "{}",
            login.body
        );
        let login_access = lv["roomAccess"].as_array().expect("roomAccess");
        assert!(
            login_access.iter().any(|row| {
                row["handle"] == sales
                    && row["caps"]
                        .as_array()
                        .is_some_and(|c| c.iter().any(|x| x == "files:read"))
            }),
            "login roomAccess: {}",
            login.body
        );
        let listed_tokens = http(
            port,
            "GET",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            None,
        );
        assert!(
            json(&listed_tokens.body)["tokens"]
                .as_array()
                .expect("tokens")
                .is_empty(),
            "list hides session: {}",
            listed_tokens.body
        );

        let fs = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={sess}&workspace={sales}&path=."),
            None,
        );
        assert_eq!(fs.status, 200, "daemon files for role session; {}", fs.body);

        let grid = http(
            port,
            "GET",
            &format!("/cli/sessions/grid?token={sess}&session=nope"),
            None,
        );
        assert_eq!(grid.status, 403, "grid; {}", grid.body);
        assert_eq!(grid.body.trim(), TERMINAL_403);

        let plat = mint(port, "bob", &["thread:read"], &[&sales]);
        let plat_before = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={}&workspace={sales}&path=.", plat.1),
            None,
        );
        assert_missing_cap(&plat_before, "files:read");

        let no_write_yet = http(
            port,
            "POST",
            &format!("/cli/fs/write-file?token={sess}"),
            Some(&format!(
                r#"{{"workspace":"{sales}","path":"notes.md","content":"n"}}"#
            )),
        );
        assert_missing_cap(&no_write_yet, "files:write");

        let leftover_update = http(
            port,
            "POST",
            &format!("/cli/skin/roles/update?token={OWNER_TOKEN}"),
            Some(
                r#"{"name":"dentist","caps":["thread:read","thread:post","files:read","files:write"]}"#,
            ),
        );
        assert_eq!(leftover_update.status, 400, "{}", leftover_update.body);
        assert!(
            leftover_update
                .body
                .contains("caps require rooms or roomAccess"),
            "{}",
            leftover_update.body
        );

        let updated = http(
            port,
            "POST",
            &format!("/cli/skin/roles/update?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"dentist","roomAccess":[{{"handle":"{sales}","caps":["thread:read","thread:post","files:read","files:write"]}}]}}"#
            )),
        );
        assert_eq!(updated.status, 200, "{}", updated.body);
        let wrote = http(
            port,
            "POST",
            &format!("/cli/fs/write-file?token={sess}"),
            Some(&format!(
                r#"{{"workspace":"{sales}","path":"notes.md","content":"n"}}"#
            )),
        );
        assert_eq!(
            wrote.status, 200,
            "live session gained files:write; {}",
            wrote.body
        );
        let plat_after = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={}&workspace={sales}&path=.", plat.1),
            None,
        );
        assert_missing_cap(&plat_after, "files:read");

        let dark = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(r#"{"name":"dark","rooms":[]}"#),
        );
        assert_eq!(dark.status, 200, "{}", dark.body);
        let assign_dark = http(
            port,
            "POST",
            &format!("/cli/skin/roles/assign?token={OWNER_TOKEN}"),
            Some(r#"{"username":"cara","role":"dark"}"#),
        );
        assert_eq!(assign_dark.status, 200, "{}", assign_dark.body);
        let cara_login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"cara","password":"s3cret-horse"}"#),
        );
        assert_eq!(cara_login.status, 200, "{}", cara_login.body);
        let cara_tok = json(&cara_login.body)["token"]
            .as_str()
            .expect("cara token")
            .to_string();
        let cara_thread = http(
            port,
            "GET",
            &format!("/cli/thread?token={cara_tok}&addr={sales}"),
            None,
        );
        assert_skin_room(&cara_thread);

        let rm_assigned = http(
            port,
            "POST",
            &format!("/cli/skin/roles/remove?token={OWNER_TOKEN}"),
            Some(r#"{"name":"dentist"}"#),
        );
        assert_eq!(rm_assigned.status, 400, "{}", rm_assigned.body);
        assert!(
            rm_assigned
                .body
                .contains("role 'dentist' is assigned; unassign guests first"),
            "{}",
            rm_assigned.body
        );
        let still = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={sess}&workspace={sales}&path=."),
            None,
        );
        assert_eq!(
            still.status, 200,
            "session still resolves after failed remove; {}",
            still.body
        );

        let unassign = http(
            port,
            "POST",
            &format!("/cli/skin/roles/unassign?token={OWNER_TOKEN}"),
            Some(r#"{"username":"bob"}"#),
        );
        assert_eq!(unassign.status, 200, "{}", unassign.body);
        let rooms_again = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"username":"bob","rooms":["{sales}"]}}"#)),
        );
        assert_eq!(rooms_again.status, 200, "{}", rooms_again.body);
        let rm = http(
            port,
            "POST",
            &format!("/cli/skin/roles/remove?token={OWNER_TOKEN}"),
            Some(r#"{"name":"dentist"}"#),
        );
        assert_eq!(rm.status, 200, "{}", rm.body);

        let bob_login2 = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"bob","password":"s3cret-horse"}"#),
        );
        let bob2 = json(&bob_login2.body);
        assert!(bob2["role"].is_null(), "{}", bob_login2.body);
        let bob2_caps = bob2["caps"].as_array().expect("caps");
        assert!(
            !bob2_caps.iter().any(|c| c == "files:read"),
            "unassigned Thread-only; {}",
            bob_login2.body
        );

        let still_username = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            Some(r#"{"username":"vercel","rooms":["x"]}"#),
        );
        assert_eq!(still_username.status, 400, "{}", still_username.body);
        assert!(
            still_username
                .body
                .contains("use name (platform label), not username"),
            "{}",
            still_username.body
        );
        let empty_plat = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            Some(r#"{"name":"emptyplat","rooms":[]}"#),
        );
        assert_eq!(empty_plat.status, 400, "{}", empty_plat.body);

        let _ = std::fs::remove_dir_all(&sales_dir);
    });
}

/// "Build and run Apps" over its old route, and (0.46.4) "Let this agent
/// manage its Apps' users" with it: the user routes these tests drive
/// follow the new switch (`skin_routes::APP_USER_ROUTES`).
/// Turning switch 1 on takes the owner's confirm (the vault's
/// `agent-access-on`, bound to `<workspace id>:apps_build`; `project` is
/// the workspace id here).
fn set_agents_manage_skin(port: u16, project: &str, enable: i64) -> Resp {
    k2_core::workspace::settings::set_agents_can_manage_app_users(project, enable == 1).expect("app users switch");
    let confirm = if enable == 1 {
        if k2_daemon::vault::get().is_err() {
            k2_daemon::vault::boot(&k2_core::paths::k2_home());
        }
        let t = k2_daemon::vault::get().expect("vault open").confirm.mint("agent-access-on", Some(&format!("{project}:apps_build")), "owner", "local-auth");
        format!(r#","confirmToken":"{t}""#)
    } else {
        String::new()
    };
    http(
        port,
        "POST",
        &format!("/cli/agents-manage-skin?token={OWNER_TOKEN}"),
        Some(&format!(r#"{{"project":"{project}","enable":{enable}{confirm}}}"#)),
    )
}

/// An agent without "Let this agent manage its Apps' users" on a user
/// route: `app_users_off`, naming the switch, never a broken passport.
fn assert_app_users_off(r: &Resp, label: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    assert!(r.body.contains("app_users_off"), "{label}: {}", r.body);
    assert!(r.body.contains("Let this agent manage its Apps' users"), "{label} names the switch: {}", r.body);
    assert!(!r.body.contains("Invalid or missing auth token"), "{label}: {}", r.body);
}

fn assert_owner_only(r: &Resp, label: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    assert!(
        r.body.contains("owner_only"),
        "{label} must teach owner_only: {}",
        r.body
    );
    assert!(
        !r.body.contains("Invalid or missing auth token"),
        "{label} must not look like a broken passport: {}",
        r.body
    );
    assert!(
        !r.body.contains("\"gated\""),
        "{label} must stay owner_only not gated: {}",
        r.body
    );
}

/// A Connect LOGIN below the route's floor is refused by the route policy
/// table with `role_required` (prd-remove-viewer-role-v1.md RV11) — not the
/// classic invalid-token text and not the agent `owner_only` teaching.
fn assert_login_role_refused(r: &Resp, label: &str, required: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body)
        .unwrap_or_else(|e| panic!("{label}: body is not JSON ({e}): {}", r.body));
    assert_eq!(v["error"], "role_required", "{label}: {}", r.body);
    assert_eq!(v["required"], required, "{label}: {}", r.body);
    assert!(!r.body.contains("owner_only"), "{label} must not be owner_only: {}", r.body);
}

fn assert_classic_forbidden(r: &Resp, label: &str) {
    assert_eq!(r.status, 403, "{label}; {}", r.body);
    assert!(
        r.body.contains("Invalid or missing auth token"),
        "{label} must stay classic forbidden: {}",
        r.body
    );
    assert!(
        !r.body.contains("owner_only"),
        "{label} must not be owner_only: {}",
        r.body
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_agents_can_manage_skin_toggle_gates_mutations() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let sales_handle = format!("skinsales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let other_handle = format!("skinother{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, _) = seed_thread_addr(&sales_handle);
        let (other_id, _) = seed_thread_addr(&other_handle);

        {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let col: i64 = conn
                .query_row(
                    "SELECT agents_can_manage_skin FROM projects WHERE id = ?1",
                    params![sales_id],
                    |r| r.get(0),
                )
                .expect("column on k2so.db projects");
            assert_eq!(col, 0, "existing projects row must default 0");
        }

        add_user(port, "stay");
        let skin_db = k2_core::paths::k2_home().join("skin.db");
        assert!(skin_db.exists(), "skin.db exists after roster write");
        let skin_conn = rusqlite::Connection::open(&skin_db).expect("open skin.db");
        let mut stmt = skin_conn
            .prepare("SELECT name FROM pragma_table_info('principals')")
            .expect("pragma");
        let cols: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .expect("cols")
            .filter_map(Result::ok)
            .collect();
        assert!(
            !cols.iter().any(|c| c == "agents_can_manage_skin"),
            "drizzle 0115 is k2so.db projects, not skin.db: {cols:?}"
        );

        let hook_a = mint_scoped_hook_for(&sales_id);
        let hook_b = mint_scoped_hook_for(&other_id);

        let list_off = http(
            port,
            "GET",
            &format!("/cli/skin/users?token={hook_a}"),
            None,
        );
        assert_eq!(
            list_off.status, 200,
            "GET list stays ungated toggle-off; {}",
            list_off.body
        );

        let owner_add = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ownerbob"}"#),
        );
        assert_eq!(
            owner_add.status, 200,
            "owner works toggle-off; {}",
            owner_add.body
        );

        let mutate_off = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook_a}"),
            Some(r#"{"username":"bob"}"#),
        );
        assert_app_users_off(&mutate_off, "default OFF agent mutate");

        let missing = http(port, "POST", "/cli/skin/users", Some(r#"{"username":"x"}"#));
        assert_classic_forbidden(&missing, "missing token mutate");
        let garbage = http(
            port,
            "POST",
            "/cli/skin/users?token=not-a-real-passport",
            Some(r#"{"username":"x"}"#),
        );
        assert_classic_forbidden(&garbage, "garbage token mutate");

        let get_toggle = http(port, "GET", "/cli/agents-manage-skin", None);
        assert_eq!(
            get_toggle.status, 405,
            "GET toggle writer 405; {}",
            get_toggle.body
        );

        let agent_toggle = http(
            port,
            "POST",
            &format!("/cli/agents-manage-skin?token={hook_a}"),
            Some(&format!(r#"{{"project":"{sales_id}","enable":1}}"#)),
        );
        assert_owner_only(&agent_toggle, "agent cannot flip the toggle");

        let member = provision_role(port, "skinmember2", "hunter2-strong-9", "member");
        let member_toggle = http(
            port,
            "POST",
            &format!("/cli/agents-manage-skin?token={member}"),
            Some(&format!(r#"{{"project":"{sales_id}","enable":1}}"#)),
        );
        assert_login_role_refused(&member_toggle, "Connect member toggle", "owner");
        let member_mutate = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={member}"),
            Some(r#"{"username":"frommember"}"#),
        );
        assert_login_role_refused(&member_mutate, "Connect member skin mutate", "owner");

        let ws_set = http(
            port,
            "POST",
            &format!("/cli/workspace/set?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"project":"{sales_id}","fields":{{"agents_can_manage_skin":1}}}}"#
            )),
        );
        assert_eq!(
            ws_set.status, 400,
            "workspace/set unknown field; {}",
            ws_set.body
        );
        assert!(
            ws_set.body.contains("unknown setting field")
                || ws_set.body.contains("unknown setting"),
            "must name the unknown field: {}",
            ws_set.body
        );
        {
            let db = k2_core::db::shared();
            let col: i64 = db
                .lock()
                .query_row(
                    "SELECT agents_can_manage_skin FROM projects WHERE id = ?1",
                    params![sales_id],
                    |r| r.get(0),
                )
                .expect("column");
            assert_eq!(col, 0, "workspace/set must not write the column");
        }

        let on = set_agents_manage_skin(port, &sales_id, 1);
        assert_eq!(on.status, 200, "owner enable; {}", on.body);
        let on_v = json(&on.body);
        assert_eq!(on_v["agentsCanManageSkin"], true, "{}", on.body);

        // agent-app-users S2: an agent adds App users only.
        let box_add = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook_a}"),
            Some(r#"{"username":"bob"}"#),
        );
        assert_owner_only(&box_add, "toggle ON agent add without an App");
        let sales_app = seed_app(&sales_id, "front");
        let add = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook_a}"),
            Some(&format!(r#"{{"username":"bob","app":"{sales_app}"}}"#)),
        );
        assert_eq!(add.status, 200, "toggle ON user add; {}", add.body);
        let add_v = json(&add.body);
        let actor = add_v["actor"].as_str().expect("actor");
        assert_ne!(actor, "owner-token", "{}", add.body);
        assert_ne!(actor, "owner", "{}", add.body);
        assert!(
            actor.starts_with("agent:"),
            "actor must be agent:<handle>: {}",
            add.body
        );

        let leftover_hook = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={hook_a}"),
            Some(&format!(
                r#"{{"name":"dentist","caps":["thread:read"],"rooms":["{sales_handle}"]}}"#
            )),
        );
        assert_eq!(
            leftover_hook.status, 400,
            "toggle ON leftover caps+rooms; {}",
            leftover_hook.body
        );
        assert!(
            leftover_hook
                .body
                .contains("use roomAccess (per-room functions), not caps+rooms"),
            "{}",
            leftover_hook.body
        );

        let role = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={hook_a}"),
            Some(&format!(
                r#"{{"name":"dentist","roomAccess":[{{"handle":"{sales_handle}","caps":["thread:read"]}}]}}"#
            )),
        );
        assert_eq!(role.status, 200, "toggle ON role create; {}", role.body);
        let role_v = json(&role.body);
        assert_ne!(role_v["actor"], "owner-token", "{}", role.body);

        let assign = http(
            port,
            "POST",
            &format!("/cli/skin/roles/assign?token={hook_a}"),
            Some(r#"{"username":"bob","role":"dentist"}"#),
        );
        assert_eq!(assign.status, 200, "toggle ON user role; {}", assign.body);

        let tok = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={hook_a}"),
            Some(&format!(
                r#"{{"name":"vercel","caps":["thread:read"],"rooms":["{sales_handle}"]}}"#
            )),
        );
        assert_eq!(tok.status, 200, "toggle ON skin-token create; {}", tok.body);
        let tok_v = json(&tok.body);
        let secret = tok_v["token"].as_str().expect("secret once");
        assert!(secret.starts_with("k2skn_"), "{secret}");
        assert_ne!(tok_v["actor"], "owner-token", "{}", tok.body);

        let list_after = http(
            port,
            "GET",
            &format!("/cli/skin-tokens?token={hook_a}"),
            None,
        );
        assert_eq!(list_after.status, 200, "{}", list_after.body);
        assert!(
            !list_after.body.contains(secret),
            "list must not echo the raw secret"
        );

        let cross = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook_b}"),
            Some(r#"{"username":"fromb"}"#),
        );
        assert_app_users_off(&cross, "hook from B while A is ON");

        let door = http(
            port,
            "POST",
            &format!("/cli/skin/front-door?token={hook_a}"),
            Some(r#"{"mode":"direct"}"#),
        );
        assert_owner_only(&door, "front-door still owner-only with toggle ON");
        assert!(
            !door.body.contains("To let this workspace's agent manage Apps")
                && !door.body.contains("Allow this agent to manage Skin Access"),
            "leftover keeps today's hint: {}",
            door.body
        );
        let hydra = http(
            port,
            "POST",
            &format!("/cli/skin/hydra?token={hook_a}"),
            Some(r#"{"enabled":true}"#),
        );
        assert_owner_only(&hydra, "hydra still owner-only with toggle ON");
        assert!(
            !hydra.body.contains("To let this workspace's agent manage Apps")
                && !hydra
                    .body
                    .contains("Allow this agent to manage Skin Access"),
            "leftover hydra keeps today's hint: {}",
            hydra.body
        );

        let guest_mutate = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={secret}"),
            Some(r#"{"username":"fromguest"}"#),
        );
        assert_classic_forbidden(&guest_mutate, "k2skn_ never manages roster");

        let key = http(
            port,
            "POST",
            &format!("/cli/api-keys/create?token={OWNER_TOKEN}"),
            Some(r#"{"label":"skin-v1-key"}"#),
        );
        assert_eq!(key.status, 200, "mint k2sk_; {}", key.body);
        let k2sk = json(&key.body)["key"].as_str().expect("k2sk_").to_string();
        assert!(k2sk.starts_with("k2sk_"), "{k2sk}");
        let v1_mutate = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={k2sk}"),
            Some(r#"{"username":"fromv1"}"#),
        );
        assert_classic_forbidden(&v1_mutate, "/v1 k2sk_ never manages");

        let off = set_agents_manage_skin(port, &sales_id, 0);
        assert_eq!(off.status, 200, "owner disable; {}", off.body);
        let after_off = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook_a}"),
            Some(r#"{"username":"afteroff"}"#),
        );
        assert_app_users_off(&after_off, "toggle OFF again");

        let room_off = http(
            port,
            "POST",
            &format!("/cli/skin/roles/room?token={hook_a}"),
            Some(&format!(
                r#"{{"name":"dentist","handle":"{sales_handle}","caps":["thread:read"]}}"#
            )),
        );
        assert_owner_only(&room_off, "toggle OFF + hook POST roles/room");
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_per_room_functions_docs_not_anna() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let anna = format!("anna{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let docs = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (anna_id, anna_pin) = seed_thread_addr(&anna);
        let (_docs_id, docs_dir) = seed_files_workspace(&docs);
        add_user(port, "bob");
        set_password(port, "bob", "s3cret-horse");

        let created = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(r#"{"name":"dentist"}"#),
        );
        assert_eq!(created.status, 200, "dark create; {}", created.body);
        let anna_room = http(
            port,
            "POST",
            &format!("/cli/skin/roles/room?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"dentist","handle":"{anna}","caps":["thread:read","thread:post"]}}"#
            )),
        );
        assert_eq!(anna_room.status, 200, "{}", anna_room.body);
        let omitted = http(
            port,
            "POST",
            &format!("/cli/skin/roles/room?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"name":"dentist","handle":"{docs}"}}"#)),
        );
        assert_eq!(
            omitted.status, 200,
            "omitted caps Thread-only; {}",
            omitted.body
        );
        let omitted_v = json(&omitted.body);
        let docs_row = omitted_v["roomAccess"]
            .as_array()
            .expect("roomAccess")
            .iter()
            .find(|r| r["handle"] == docs)
            .expect("docs row");
        let docs_caps = docs_row["caps"].as_array().expect("caps");
        assert!(
            !docs_caps.iter().any(|c| c == "files:read"),
            "omitted caps must not grant files: {}",
            omitted.body
        );

        let docs_files = http(
            port,
            "POST",
            &format!("/cli/skin/roles/room?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"dentist","handle":"{docs}","caps":["thread:read","thread:post","files:read"]}}"#
            )),
        );
        assert_eq!(docs_files.status, 200, "{}", docs_files.body);

        let dup = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"dupes","roomAccess":[{{"handle":"{anna}"}},{{"handle":"{anna}"}}]}}"#
            )),
        );
        assert_eq!(dup.status, 400, "duplicate handle; {}", dup.body);

        let get_twin = http(port, "GET", "/cli/skin/roles/room", None);
        assert_eq!(get_twin.status, 405, "GET roles/room; {}", get_twin.body);

        let assign = http(
            port,
            "POST",
            &format!("/cli/skin/roles/assign?token={OWNER_TOKEN}"),
            Some(r#"{"username":"bob","role":"dentist"}"#),
        );
        assert_eq!(assign.status, 200, "{}", assign.body);

        let login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"bob","password":"s3cret-horse"}"#),
        );
        assert_eq!(login.status, 200, "{}", login.body);
        let lv = json(&login.body);
        let sess = lv["token"].as_str().expect("token").to_string();
        assert!(lv["roomAccess"].as_array().is_some(), "{}", login.body);

        let files_anna = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={sess}&workspace={anna}&path=."),
            None,
        );
        assert_missing_cap(&files_anna, "files:read");
        assert!(
            !files_anna.body.contains("skin_room"),
            "anna files must be missing cap not skin_room: {}",
            files_anna.body
        );
        let files_docs = http(
            port,
            "GET",
            &format!("/cli/fs/read-dir?token={sess}&workspace={docs}&path=."),
            None,
        );
        assert_eq!(files_docs.status, 200, "docs files; {}", files_docs.body);

        let thread_anna = http(
            port,
            "GET",
            &format!("/cli/thread?token={sess}&addr={anna}"),
            None,
        );
        assert_eq!(thread_anna.status, 200, "{}", thread_anna.body);
        let post = http(
            port,
            "POST",
            &format!("/cli/thread/post?token={sess}"),
            Some(&format!(r#"{{"addr":"{anna}","text":"hello from bob"}}"#)),
        );
        assert_eq!(post.status, 200, "{}", post.body);
        assert_eq!(json(&post.body)["from"], "bob", "{}", post.body);

        let live_pin = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            WorkspaceSession::get(&conn, &anna_id)
                .ok()
                .flatten()
                .and_then(|s| s.session_id)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| anna_pin.clone())
        };
        futures_block(async {
            let url = format!(
                "ws://127.0.0.1:{port}/cli/overlay/events?conversation={live_pin}&token={sess}"
            );
            let (_ws, resp) = tokio_tungstenite::connect_async(&url)
                .await
                .expect("overlay anna must upgrade");
            assert_eq!(resp.status(), 101, "overlay anna; {resp:?}");
        });

        let files_ws_anna = http(
            port,
            "GET",
            &format!("/cli/fs/events?workspace={anna}&token={sess}"),
            None,
        );
        assert_eq!(files_ws_anna.status, 403, "{}", files_ws_anna.body);
        assert_missing_cap(&files_ws_anna, "files:read");
        assert_ne!(files_ws_anna.status, 101);

        let grid = http(
            port,
            "GET",
            &format!("/cli/sessions/grid?token={sess}&session=nope"),
            None,
        );
        assert_eq!(grid.status, 403, "{}", grid.body);
        assert_eq!(grid.body.trim(), TERMINAL_403);

        let fs_official = http(port, "GET", &format!("/cli/fs/info?token={sess}"), None);
        assert!(
            fs_official.status == 403 || fs_official.status == 404,
            "official fs still not a skin door; {}",
            fs_official.body
        );

        let files_only = http(
            port,
            "POST",
            &format!("/cli/skin/roles/room?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"dentist","handle":"{anna}","caps":["files:read"]}}"#
            )),
        );
        assert_eq!(files_only.status, 200, "{}", files_only.body);
        let agents = http(port, "GET", &format!("/cli/skin/agents?token={sess}"), None);
        assert_eq!(
            agents.status, 200,
            "files-only room still lists; {}",
            agents.body
        );
        let agents_v = json(&agents.body);
        let list = agents_v["agents"].as_array().expect("agents");
        assert!(
            list.iter().any(|a| a["handle"] == anna),
            "files-only anna must appear: {}",
            agents.body
        );

        let dark = http(
            port,
            "POST",
            &format!("/cli/skin/roles/update?token={OWNER_TOKEN}"),
            Some(r#"{"name":"dentist","roomAccess":[]}"#),
        );
        assert_eq!(dark.status, 200, "{}", dark.body);
        let empty_thread = http(
            port,
            "GET",
            &format!("/cli/thread?token={sess}&addr={anna}"),
            None,
        );
        assert_skin_room(&empty_thread);

        let plat = mint(port, "vercel", &["thread:read"], &[&anna]);
        let plat_pass = k2_core::skin::resolve_skin_token(&plat.1).expect("platform");
        assert!(!plat_pass.session);
        assert!(plat_pass.room_policy.is_empty());

        let _ = anna_id;
        let _ = std::fs::remove_dir_all(&docs_dir);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_password_forgot_reset_change_matrix() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("pwreset{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        add_user(port, "cara");
        set_password(port, "cara", "s3cret-horse");
        set_email(port, "cara", "cara@clinic.com");
        add_user(port, "mintonly");
        let (_plat_id, plat_tok) = mint(port, "ops", &["thread:read"], &[&handle]);

        for p in [
            "/cli/skin/password/forgot",
            "/cli/skin/password/reset",
            "/cli/skin/password/change",
        ] {
            let g = http(port, "GET", p, None);
            assert_eq!(g.status, 405, "GET {p}; {}", g.body);
            assert!(
                g.body.contains("POST required") || g.body.contains("method not allowed"),
                "GET {p}; {}",
                g.body
            );
        }

        let login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"cara","password":"s3cret-horse"}"#),
        );
        assert_eq!(login.status, 200, "{}", login.body);
        let sess = json(&login.body)["token"]
            .as_str()
            .expect("session")
            .to_string();

        let guest_forgot = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={sess}"),
            Some(r#"{"username":"cara"}"#),
        );
        assert_eq!(
            guest_forgot.status, 403,
            "guest session; {}",
            guest_forgot.body
        );
        assert_ne!(guest_forgot.status, 200);

        let hook = mint_scoped_hook();
        let hook_forgot = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={hook}"),
            Some(r#"{"username":"cara"}"#),
        );
        assert_eq!(hook_forgot.status, 403, "agent hook; {}", hook_forgot.body);
        assert!(
            hook_forgot.body.contains("owner_only") || hook_forgot.body.contains("forbidden"),
            "{}",
            hook_forgot.body
        );

        let member = provision_role(port, "opuser", "op-pass-word", "member");
        let member_forgot = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={member}"),
            Some(r#"{"username":"cara"}"#),
        );
        assert_eq!(
            member_forgot.status, 403,
            "Connect member; {}",
            member_forgot.body
        );

        let missing = http(
            port,
            "POST",
            "/cli/skin/password/forgot",
            Some(r#"{"username":"cara"}"#),
        );
        assert_eq!(missing.status, 401, "missing token; {}", missing.body);

        let garbage = http(
            port,
            "POST",
            "/cli/skin/password/forgot?token=not-a-real-passport",
            Some(r#"{"username":"cara"}"#),
        );
        assert_eq!(garbage.status, 401, "garbage; {}", garbage.body);

        let owner_ghost = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ghost-user"}"#),
        );
        assert_eq!(owner_ghost.status, 200, "{}", owner_ghost.body);
        assert_forgot_miss(&owner_ghost.body);

        let owner_ghost2 = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ghost-user"}"#),
        );
        assert_eq!(
            owner_ghost2.status, 429,
            "60s even when no user; {}",
            owner_ghost2.body
        );

        let invalid = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"X"}"#),
        );
        assert_eq!(invalid.status, 200, "invalid format; {}", invalid.body);
        assert_forgot_miss(&invalid.body);

        let null_hash = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"mintonly"}"#),
        );
        assert_eq!(null_hash.status, 200, "{}", null_hash.body);
        assert_forgot_miss(&null_hash.body);

        let first = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"cara"}"#),
        );
        assert_eq!(first.status, 200, "{}", first.body);
        let fv = json(&first.body);
        let t1 = fv["token"].as_str().expect("token once").to_string();
        assert!(!t1.starts_with("k2skn_"), "{t1}");
        assert!(!t1.is_empty());
        assert!(!first.body.contains("k2skn_"), "{}", first.body);
        assert_eq!(fv["email"], "cara@clinic.com", "{}", first.body);
        assert!(fv["expiresAt"].as_i64().is_some(), "{}", first.body);

        let first_again = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"cara"}"#),
        );
        assert_eq!(
            first_again.status, 429,
            "second owner mint 60s; {}",
            first_again.body
        );

        let plat_mint = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={plat_tok}"),
            Some(r#"{"username":"docs-guest"}"#),
        );
        assert_eq!(
            plat_mint.status, 200,
            "platform --name other username; {}",
            plat_mint.body
        );
        assert_forgot_miss(&plat_mint.body);

        let consume_old_sess = http(
            port,
            "POST",
            "/cli/skin/password/reset",
            Some(&format!(r#"{{"token":"{t1}","password":"new-pass-word"}}"#)),
        );
        assert_eq!(consume_old_sess.status, 200, "{}", consume_old_sess.body);
        let cv = json(&consume_old_sess.body);
        assert_eq!(cv["ok"], true, "{}", consume_old_sess.body);
        assert!(cv.get("token").is_none(), "consume must not mint a session");
        assert!(!consume_old_sess.body.contains("k2skn_"));
        assert!(
            header_value(&consume_old_sess.headers, "set-cookie").is_none(),
            "consume must not Set-Cookie; {}",
            consume_old_sess.headers
        );

        let dead_sess = http(
            port,
            "GET",
            &format!("/cli/thread?token={sess}&addr={handle}"),
            None,
        );
        assert_eq!(dead_sess.status, 401, "old session; {}", dead_sess.body);
        let plat_live = http(
            port,
            "GET",
            &format!("/cli/thread?token={plat_tok}&addr={handle}"),
            None,
        );
        assert_eq!(
            plat_live.status, 200,
            "platform survives consume; {}",
            plat_live.body
        );

        let reuse = http(
            port,
            "POST",
            "/cli/skin/password/reset",
            Some(&format!(r#"{{"token":"{t1}","password":"new-pass-word"}}"#)),
        );
        assert_eq!(reuse.status, 401, "single-use; {}", reuse.body);
        assert_eq!(
            reuse.body.trim(),
            r#"{"error":"invalid or expired reset token"}"#
        );

        let bad = http(
            port,
            "POST",
            "/cli/skin/password/reset",
            Some(r#"{"token":"not-a-token","password":"new-pass-word"}"#),
        );
        assert_eq!(bad.status, 401, "{}", bad.body);
        assert_eq!(bad.body, reuse.body, "bad and used share the 401 body");

        let empty = http(
            port,
            "POST",
            "/cli/skin/password/reset",
            Some(r#"{"token":"x","password":""}"#),
        );
        assert_eq!(empty.status, 400, "{}", empty.body);
        let short = http(
            port,
            "POST",
            "/cli/skin/password/reset",
            Some(r#"{"token":"x","password":"short"}"#),
        );
        assert_eq!(short.status, 400, "{}", short.body);

        let query_only = http(
            port,
            "POST",
            &format!("/cli/skin/password/reset?token={t1}"),
            Some(r#"{"password":"new-pass-word"}"#),
        );
        assert_eq!(
            query_only.status, 400,
            "body-only token; {}",
            query_only.body
        );

        let relogin = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"cara","password":"new-pass-word"}"#),
        );
        assert_eq!(relogin.status, 200, "{}", relogin.body);
        let sess2 = json(&relogin.body)["token"]
            .as_str()
            .expect("session2")
            .to_string();

        let wrong_old = http(
            port,
            "POST",
            &format!("/cli/skin/password/change?token={sess2}"),
            Some(r#"{"oldPassword":"nope-nope","password":"third-pass"}"#),
        );
        assert_eq!(wrong_old.status, 401, "{}", wrong_old.body);
        assert_eq!(wrong_old.body.trim(), r#"{"error":"invalid password"}"#);

        let plat_change = http(
            port,
            "POST",
            &format!("/cli/skin/password/change?token={plat_tok}"),
            Some(r#"{"oldPassword":"new-pass-word","password":"third-pass"}"#),
        );
        assert_eq!(plat_change.status, 403, "platform; {}", plat_change.body);

        let change = http(
            port,
            "POST",
            &format!("/cli/skin/password/change?token={sess2}"),
            Some(
                r#"{"oldPassword":"new-pass-word","password":"third-pass","username":"mintonly"}"#,
            ),
        );
        assert_eq!(change.status, 200, "{}", change.body);
        assert_eq!(json(&change.body)["ok"], true);

        let dead2 = http(
            port,
            "GET",
            &format!("/cli/thread?token={sess2}&addr={handle}"),
            None,
        );
        assert_eq!(dead2.status, 401, "change revokes caller; {}", dead2.body);

        let relogin3 = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"cara","password":"third-pass"}"#),
        );
        assert_eq!(relogin3.status, 200, "new password; {}", relogin3.body);
        assert!(
            json(&relogin3.body).get("token").is_some(),
            "{}",
            relogin3.body
        );

        let sess3 = json(&relogin3.body)["token"]
            .as_str()
            .expect("session3")
            .to_string();
        let guest_users_pw = http(
            port,
            "POST",
            &format!("/cli/skin/users/password?token={sess3}"),
            Some(r#"{"username":"cara","password":"nope"}"#),
        );
        assert_eq!(
            guest_users_pw.status, 403,
            "session cannot users/password; {}",
            guest_users_pw.body
        );
        let plat_users_pw = http(
            port,
            "POST",
            &format!("/cli/skin/users/password?token={plat_tok}"),
            Some(r#"{"username":"cara","password":"nope"}"#),
        );
        assert_eq!(
            plat_users_pw.status, 403,
            "platform cannot users/password; {}",
            plat_users_pw.body
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_guest_email_create_login_forgot_matrix() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("pwemail{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        let created = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            Some(r#"{"username":"jane","email":"Jane@Clinic.COM","password":"s3cret-horse"}"#),
        );
        assert_eq!(created.status, 200, "{}", created.body);
        let cv = json(&created.body);
        assert_eq!(cv["username"], "jane", "{}", created.body);
        assert_eq!(cv["email"], "jane@clinic.com", "{}", created.body);
        assert_eq!(cv["hasPassword"], true, "{}", created.body);
        // 0.46.6: the owner typed it, so it is temporary; this test signs in
        // as jane by email, so she keeps it as her own.
        assert_eq!(cv["passwordMustChange"], true, "{}", created.body);
        test_harness::guest_with_own_password("jane", "s3cret-horse");

        let get_email = http(
            port,
            "GET",
            &format!("/cli/skin/users/email?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(get_email.status, 405, "GET users/email; {}", get_email.body);

        let dup = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            Some(r#"{"username":"bob","email":"jane@clinic.com"}"#),
        );
        assert_eq!(dup.status, 400, "duplicate email; {}", dup.body);
        assert!(
            dup.body.contains("already in use") || dup.body.contains("invalid"),
            "{}",
            dup.body
        );

        let invalid = http(
            port,
            "POST",
            &format!("/cli/skin/users/email?token={OWNER_TOKEN}"),
            Some(r#"{"username":"jane","email":"not-an-email"}"#),
        );
        assert_eq!(invalid.status, 400, "owner invalid email; {}", invalid.body);

        let login_email = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"jane@clinic.com","password":"s3cret-horse"}"#),
        );
        assert_eq!(login_email.status, 200, "{}", login_email.body);
        let lv = json(&login_email.body);
        assert_eq!(lv["ok"], true, "{}", login_email.body);
        assert_eq!(lv["username"], "jane", "{}", login_email.body);
        assert!(
            lv.get("email").is_none(),
            "login JSON must not include email; {}",
            login_email.body
        );
        assert!(lv["token"].as_str().unwrap().starts_with("k2skn_"));

        let login_user = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"jane","password":"s3cret-horse"}"#),
        );
        assert_eq!(login_user.status, 200, "{}", login_user.body);

        let bad_email_login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"not-an-email@","password":"s3cret-horse"}"#),
        );
        assert_eq!(
            bad_email_login.status, 401,
            "invalid email login is generic; {}",
            bad_email_login.body
        );

        let sess = lv["token"].as_str().expect("session").to_string();
        let guest_email = http(
            port,
            "POST",
            &format!("/cli/skin/users/email?token={sess}"),
            Some(r#"{"username":"jane","email":"other@clinic.com"}"#),
        );
        assert_eq!(
            guest_email.status, 403,
            "session cannot users/email; {}",
            guest_email.body
        );

        let (_plat_id, plat_tok) = mint(port, "ops", &["thread:read"], &[&handle]);
        let plat_email = http(
            port,
            "POST",
            &format!("/cli/skin/users/email?token={plat_tok}"),
            Some(r#"{"username":"jane","email":"other@clinic.com"}"#),
        );
        assert_eq!(
            plat_email.status, 403,
            "platform cannot users/email; {}",
            plat_email.body
        );

        let plat_at = http(
            port,
            "POST",
            &format!("/cli/skin-tokens?token={OWNER_TOKEN}"),
            Some(&format!(
                r#"{{"name":"jane@clinic.com","caps":["thread:read"],"rooms":["{handle}"]}}"#
            )),
        );
        assert_eq!(
            plat_at.status, 400,
            "platform --name still rejects @; {}",
            plat_at.body
        );

        let forgot_email = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"jane@clinic.com"}"#),
        );
        assert_eq!(forgot_email.status, 200, "{}", forgot_email.body);
        let fe = json(&forgot_email.body);
        assert_eq!(fe["ok"], true, "{}", forgot_email.body);
        assert!(fe["token"].as_str().is_some(), "{}", forgot_email.body);
        assert_eq!(fe["email"], "jane@clinic.com", "{}", forgot_email.body);
        assert!(fe["expiresAt"].as_i64().is_some(), "{}", forgot_email.body);

        let forgot_bad = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"not-an-email@"}"#),
        );
        assert_eq!(
            forgot_bad.status, 200,
            "invalid email forgot is miss not 400; {}",
            forgot_bad.body
        );
        assert_forgot_miss(&forgot_bad.body);

        add_user(port, "noemail");
        set_password(port, "noemail", "s3cret-horse");
        let no_email_mint = http(
            port,
            "POST",
            &format!("/cli/skin/password/forgot?token={OWNER_TOKEN}"),
            Some(r#"{"username":"noemail"}"#),
        );
        assert_eq!(no_email_mint.status, 200, "{}", no_email_mint.body);
        assert_forgot_miss(&no_email_mint.body);

        let cleared = http(
            port,
            "POST",
            &format!("/cli/skin/users/email?token={OWNER_TOKEN}"),
            Some(r#"{"username":"jane","email":""}"#),
        );
        assert_eq!(cleared.status, 200, "{}", cleared.body);
        assert!(json(&cleared.body)["email"].is_null(), "{}", cleared.body);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_guest_full_name_owner_set_clear_and_list() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skinfull{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, _) = seed_thread_addr(&handle);
        add_user(port, "ada");

        let listed = http(
            port,
            "GET",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(listed.status, 200, "{}", listed.body);
        let listed_v = json(&listed.body);
        let users = listed_v["users"].as_array().cloned().unwrap_or_default();
        let ada = users
            .iter()
            .find(|u| u["username"] == "ada")
            .expect("ada on the list");
        assert!(
            ada.get("fullName").is_some(),
            "user list must include fullName: {}",
            listed.body
        );
        assert!(ada["fullName"].is_null(), "{}", listed.body);
        assert!(
            !listed.body.contains("password_hash") && !listed.body.contains("passwordHash"),
            "list must not include secrets: {}",
            listed.body
        );

        let get_name = http(
            port,
            "GET",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(
            get_name.status, 405,
            "GET users/full-name; {}",
            get_name.body
        );

        let slash = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ada","fullName":"Ada/Lovelace: MD"}"#),
        );
        assert_eq!(slash.status, 200, "{}", slash.body);
        assert_eq!(
            json(&slash.body)["fullName"],
            "Ada/Lovelace: MD",
            "{}",
            slash.body
        );
        assert_eq!(json(&slash.body)["username"], "ada", "{}", slash.body);

        let dirty = format!("A\u{1b}\n{}", "x".repeat(80));
        let body = serde_json::json!({"username": "ada", "fullName": dirty}).to_string();
        let sanitized = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some(&body),
        );
        assert_eq!(sanitized.status, 200, "{}", sanitized.body);
        let sanitized_v = json(&sanitized.body);
        let name = sanitized_v["fullName"]
            .as_str()
            .expect("fullName string")
            .to_string();
        assert!(!name.contains('\u{1b}'), "{name:?}");
        assert!(!name.contains('\n'), "{name:?}");
        assert!(!name.chars().any(|c| c.is_control()), "{name:?}");
        assert_eq!(name.chars().count(), 64, "{name:?}");
        assert!(name.starts_with("Ax"), "{name:?}");

        let after = http(
            port,
            "GET",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(after.status, 200, "{}", after.body);
        let after_v = json(&after.body);
        let ada_after = after_v["users"]
            .as_array()
            .and_then(|rows| rows.iter().find(|u| u["username"] == "ada"))
            .expect("ada");
        assert_eq!(
            ada_after["fullName"].as_str(),
            Some(name.as_str()),
            "{}",
            after.body
        );

        let trimmed = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ada","fullName":"  Ada  "}"#),
        );
        assert_eq!(trimmed.status, 200, "{}", trimmed.body);
        assert_eq!(json(&trimmed.body)["fullName"], "Ada", "{}", trimmed.body);

        let cleared = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ada","fullName":""}"#),
        );
        assert_eq!(cleared.status, 200, "{}", cleared.body);
        assert!(
            json(&cleared.body)["fullName"].is_null(),
            "{}",
            cleared.body
        );

        let set_again = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ada","fullName":"Ada"}"#),
        );
        assert_eq!(set_again.status, 200, "{}", set_again.body);
        let omitted = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ada"}"#),
        );
        assert_eq!(omitted.status, 200, "{}", omitted.body);
        assert!(
            json(&omitted.body)["fullName"].is_null(),
            "{}",
            omitted.body
        );

        let controls = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some("{\"username\":\"ada\",\"fullName\":\"\\u001b\\n\\t\"}"),
        );
        assert_eq!(controls.status, 200, "{}", controls.body);
        assert!(
            json(&controls.body)["fullName"].is_null(),
            "{}",
            controls.body
        );

        let unknown = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={OWNER_TOKEN}"),
            Some(r#"{"username":"ghost","fullName":"Nope"}"#),
        );
        assert_eq!(unknown.status, 400, "{}", unknown.body);

        let missing = http(
            port,
            "POST",
            "/cli/skin/users/full-name",
            Some(r#"{"username":"ada","fullName":"Nope"}"#),
        );
        assert_eq!(missing.status, 403, "missing token; {}", missing.body);

        let member = provision_role(port, "fullmember", "hunter2-strong-9", "member");
        let member_set = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={member}"),
            Some(r#"{"username":"ada","fullName":"Member"}"#),
        );
        assert_eq!(
            member_set.status, 403,
            "member rejected; {}",
            member_set.body
        );

        set_password(port, "ada", "s3cret-horse");
        let login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"ada","password":"s3cret-horse"}"#),
        );
        assert_eq!(login.status, 200, "{}", login.body);
        let sess = json(&login.body)["token"]
            .as_str()
            .expect("session")
            .to_string();
        let guest = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={sess}"),
            Some(r#"{"username":"ada","fullName":"Guest"}"#),
        );
        assert_eq!(guest.status, 403, "session rejected; {}", guest.body);

        let (_plat_id, plat_tok) = mint(port, "ops", &["thread:read"], &[&handle]);
        let plat = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={plat_tok}"),
            Some(r#"{"username":"ada","fullName":"Plat"}"#),
        );
        assert_eq!(plat.status, 403, "platform rejected; {}", plat.body);

        let hook = mint_scoped_hook_for(&sales_id);
        let on = set_agents_manage_skin(port, &sales_id, 1);
        assert_eq!(on.status, 200, "owner enable manage; {}", on.body);
        let agent_app = seed_app(&sales_id, "desk");
        let agent_add = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook}"),
            Some(&format!(r#"{{"username":"fromagent","app":"{agent_app}"}}"#)),
        );
        assert_eq!(
            agent_add.status, 200,
            "toggle ON still adds users; {}",
            agent_add.body
        );
        let agent_name = http(
            port,
            "POST",
            &format!("/cli/skin/users/full-name?token={hook}"),
            Some(r#"{"username":"ada","fullName":"Agent"}"#),
        );
        assert_eq!(
            agent_name.status, 403,
            "agent rejected even with manage ON; {}",
            agent_name.body
        );
        assert!(
            agent_name.body.contains("owner_only"),
            "valid hook on full-name teaches owner_only: {}",
            agent_name.body
        );
        assert!(
            !agent_name.body.contains("To let this workspace's agent manage Apps"),
            "full-name must not ride the manage-skin toggle: {}",
            agent_name.body
        );

        let final_list = http(
            port,
            "GET",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(final_list.status, 200, "{}", final_list.body);
        let final_v = json(&final_list.body);
        let ada_final = final_v["users"]
            .as_array()
            .and_then(|rows| rows.iter().find(|u| u["username"] == "ada"))
            .expect("ada");
        assert!(
            ada_final["fullName"].is_null(),
            "non-owner writes must not stick: {}",
            final_list.body
        );
    });
}

/// Owner-only agent mark (`POST /cli/skin/users/agent`). Guests, platform
/// passes, Member logins and agent hooks (even with manage ON) are refused,
/// and nothing they send changes the mark.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_guest_agent_mark_is_owner_only() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skinagent{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, _) = seed_thread_addr(&handle);
        add_user(port, "bot");
        let mark_path = format!("/cli/skin/users/agent?token={OWNER_TOKEN}");
        let listed_bot = || {
            let r = http(port, "GET", &format!("/cli/skin/users?token={OWNER_TOKEN}"), None);
            assert_eq!(r.status, 200, "{}", r.body);
            json(&r.body)["users"]
                .as_array()
                .and_then(|rows| rows.iter().find(|u| u["username"] == "bot").cloned())
                .expect("bot listed")
        };
        assert!(listed_bot()["agentWorkspace"].is_null());

        let get = http(port, "GET", &mark_path, None);
        assert_eq!(get.status, 405, "GET users/agent; {}", get.body);

        let body = serde_json::json!({"username": "bot", "workspace": handle}).to_string();
        let set = http(port, "POST", &mark_path, Some(&body));
        assert_eq!(set.status, 200, "{}", set.body);
        assert_eq!(json(&set.body)["agentWorkspace"], sales_id.as_str(), "{}", set.body);
        assert_eq!(json(&set.body)["agentHandle"], handle.as_str(), "{}", set.body);
        assert_eq!(listed_bot()["agentWorkspace"], sales_id.as_str());

        let missing_ws = http(port, "POST", &mark_path, Some(r#"{"username":"bot"}"#));
        assert_eq!(missing_ws.status, 400, "no silent unmark; {}", missing_ws.body);
        assert_eq!(listed_bot()["agentWorkspace"], sales_id.as_str());
        let unknown_ws = http(
            port,
            "POST",
            &mark_path,
            Some(r#"{"username":"bot","workspace":"no-such-workspace"}"#),
        );
        assert_eq!(unknown_ws.status, 400, "{}", unknown_ws.body);
        let unknown_user = http(
            port,
            "POST",
            &mark_path,
            Some(&serde_json::json!({"username": "ghost", "workspace": handle}).to_string()),
        );
        assert_eq!(unknown_user.status, 400, "{}", unknown_user.body);

        // Nobody but the owner can clear (or set) it.
        let clear_body = r#"{"username":"bot","clear":true}"#;
        let missing = http(port, "POST", "/cli/skin/users/agent", Some(clear_body));
        assert_eq!(missing.status, 403, "missing token; {}", missing.body);
        let member = provision_role(port, "markmember", "hunter2-strong-9", "member");
        let r = http(port, "POST", &format!("/cli/skin/users/agent?token={member}"), Some(clear_body));
        assert_eq!(r.status, 403, "member rejected; {}", r.body);

        set_password(port, "bot", "s3cret-horse");
        let login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"bot","password":"s3cret-horse"}"#),
        );
        assert_eq!(login.status, 200, "{}", login.body);
        let sess = json(&login.body)["token"].as_str().expect("session").to_string();
        let r = http(port, "POST", &format!("/cli/skin/users/agent?token={sess}"), Some(clear_body));
        assert_eq!(r.status, 403, "the marked guest itself rejected; {}", r.body);

        let (_plat_id, plat_tok) = mint(port, "ops", &["thread:read"], &[&handle]);
        let r = http(port, "POST", &format!("/cli/skin/users/agent?token={plat_tok}"), Some(clear_body));
        assert_eq!(r.status, 403, "platform rejected; {}", r.body);

        let hook = mint_scoped_hook_for(&sales_id);
        let on = set_agents_manage_skin(port, &sales_id, 1);
        assert_eq!(on.status, 200, "owner enable manage; {}", on.body);
        let r = http(port, "POST", &format!("/cli/skin/users/agent?token={hook}"), Some(clear_body));
        assert_eq!(r.status, 403, "agent rejected even with manage ON; {}", r.body);
        assert!(r.body.contains("owner_only"), "{}", r.body);
        // A manage-ON hook adding a user cannot smuggle a mark in the body.
        let smuggle = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={hook}"),
            Some(&serde_json::json!({"username": "smuggled", "app": seed_app(&sales_id, "mark"), "agentWorkspace": sales_id, "agent_workspace": sales_id, "workspace": handle}).to_string()),
        );
        assert_eq!(smuggle.status, 200, "{}", smuggle.body);
        let r = http(port, "GET", &format!("/cli/skin/users?token={OWNER_TOKEN}"), None);
        let smuggled = json(&r.body)["users"]
            .as_array()
            .and_then(|rows| rows.iter().find(|u| u["username"] == "smuggled").cloned())
            .expect("smuggled listed");
        assert!(smuggled["agentWorkspace"].is_null(), "{smuggled}");

        assert_eq!(listed_bot()["agentWorkspace"], sales_id.as_str(), "non-owner writes must not stick");

        let both = http(
            port,
            "POST",
            &mark_path,
            Some(&serde_json::json!({"username": "bot", "workspace": handle, "clear": true}).to_string()),
        );
        assert_eq!(both.status, 400, "{}", both.body);
        let cleared = http(port, "POST", &mark_path, Some(clear_body));
        assert_eq!(cleared.status, 200, "{}", cleared.body);
        assert!(json(&cleared.body)["agentWorkspace"].is_null(), "{}", cleared.body);
        assert!(listed_bot()["agentWorkspace"].is_null());
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_grants_owner_crud_non_owner_rejected_login_without_grant() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let handle = format!("skingrant{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, _) = seed_thread_addr(&handle);
        // S24-11: a kind=app grant target must be `host` or a published
        // service that exists (an unknown App is a 400).
        let booking = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            k2_core::published_services::insert(
                &conn,
                &sales_id,
                "booking",
                k2_core::published_services::CMD_SKIN_SENTINEL,
                "/tmp",
                1,
                k2_core::published_services::EXPOSE_LOCAL,
                k2_core::published_services::DESIRED_STOPPED,
                k2_core::published_services::KIND_SKIN,
                "",
            )
            .expect("booking service row")
            .id
        };
        add_user(port, "ada");
        add_user(port, "bob");
        set_password(port, "ada", "s3cret-horse");
        set_password(port, "bob", "s3cret-horse");

        let users = http(
            port,
            "GET",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(users.status, 200, "{}", users.body);
        let users_v = json(&users.body);
        let ada_id = users_v["users"]
            .as_array()
            .and_then(|rows| rows.iter().find(|u| u["username"] == "ada"))
            .and_then(|u| u["id"].as_str())
            .expect("ada id")
            .to_string();

        let role = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(r#"{"name":"guest","rooms":[]}"#),
        );
        assert_eq!(role.status, 200, "role create without appId; {}", role.body);
        let role_v = json(&role.body);
        assert!(
            role_v.get("appId").is_some() && role_v["appId"].is_null(),
            "new role stays host-wide: {}",
            role.body
        );
        let role_id = role_v["id"].as_str().expect("role id").to_string();

        let get_del = http(
            port,
            "GET",
            &format!("/cli/skin/grants/delete?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(get_del.status, 405, "GET grants/delete; {}", get_del.body);
        assert!(get_del.body.contains("POST required"), "{}", get_del.body);

        let no_role = http(
            port,
            "POST",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "app",
                    "targetId": booking,
                })
                .to_string(),
            ),
        );
        assert_eq!(no_role.status, 400, "{}", no_role.body);
        assert!(no_role.body.contains("roleId"), "{}", no_role.body);
        let unknown_app = http(
            port,
            "POST",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "app",
                    "targetId": "no-such-app",
                    "roleId": role_id,
                })
                .to_string(),
            ),
        );
        assert_eq!(unknown_app.status, 400, "{}", unknown_app.body);
        assert!(unknown_app.body.contains("unknown app"), "{}", unknown_app.body);

        let mailbox_role = http(
            port,
            "POST",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "mailbox",
                    "targetId": "box",
                    "roleId": role_id,
                    "scope": "may-read",
                })
                .to_string(),
            ),
        );
        assert_eq!(mailbox_role.status, 400, "{}", mailbox_role.body);
        assert!(
            mailbox_role.body.contains("kind=app"),
            "{}",
            mailbox_role.body
        );

        let created = http(
            port,
            "POST",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "app",
                    "targetId": booking,
                    "roleId": role_id,
                })
                .to_string(),
            ),
        );
        assert_eq!(created.status, 200, "{}", created.body);
        let created_v = json(&created.body);
        let grant_id = created_v["id"].as_str().expect("grant id").to_string();
        assert_eq!(created_v["kind"], "app", "{}", created.body);
        assert_eq!(created_v["roleId"], role_id, "{}", created.body);
        assert!(created_v["scope"].is_null(), "{}", created.body);

        let dup = http(
            port,
            "POST",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "app",
                    "targetId": booking,
                    "role": "guest",
                })
                .to_string(),
            ),
        );
        assert_eq!(dup.status, 400, "{}", dup.body);
        assert!(dup.body.contains("already exists"), "{}", dup.body);

        let listed = http(
            port,
            "GET",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(listed.status, 200, "{}", listed.body);
        let listed_v = json(&listed.body);
        let rows = listed_v["grants"].as_array().expect("grants");
        assert!(rows.iter().any(|g| g["id"] == grant_id), "{}", listed.body);

        let missing = http(
            port,
            "POST",
            "/cli/skin/grants",
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "app",
                    "targetId": "other",
                    "roleId": role_id,
                })
                .to_string(),
            ),
        );
        assert_eq!(missing.status, 403, "missing token; {}", missing.body);

        let member = provision_role(port, "grantmember", "hunter2-strong-9", "member");
        let member_add = http(
            port,
            "POST",
            &format!("/cli/skin/grants?token={member}"),
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "app",
                    "targetId": "other",
                    "roleId": role_id,
                })
                .to_string(),
            ),
        );
        assert_eq!(
            member_add.status, 403,
            "member rejected; {}",
            member_add.body
        );
        let member_list = http(
            port,
            "GET",
            &format!("/cli/skin/grants?token={member}"),
            None,
        );
        assert_eq!(
            member_list.status, 403,
            "member list rejected; {}",
            member_list.body
        );

        let hook = mint_scoped_hook_for(&sales_id);
        let on = set_agents_manage_skin(port, &sales_id, 1);
        assert_eq!(on.status, 200, "owner enable manage; {}", on.body);
        let agent_role = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={hook}"),
            Some(r#"{"name":"fromagent","rooms":[]}"#),
        );
        assert_eq!(
            agent_role.status, 200,
            "role routes stay agent verbs; {}",
            agent_role.body
        );
        let agent_grant = http(
            port,
            "POST",
            &format!("/cli/skin/grants?token={hook}"),
            Some(
                &serde_json::json!({
                    "subjectKind": "principal",
                    "subjectId": ada_id,
                    "kind": "app",
                    "targetId": "other",
                    "roleId": role_id,
                })
                .to_string(),
            ),
        );
        assert_eq!(
            agent_grant.status, 403,
            "agent rejected even with manage ON; {}",
            agent_grant.body
        );
        assert!(
            agent_grant.body.contains("owner_only"),
            "valid hook on grants teaches owner_only: {}",
            agent_grant.body
        );

        let bob_id = users_v["users"]
            .as_array()
            .and_then(|rows| rows.iter().find(|u| u["username"] == "bob"))
            .and_then(|u| u["id"].as_str())
            .expect("bob id")
            .to_string();
        let bob_login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"bob","password":"s3cret-horse"}"#),
        );
        assert_eq!(
            bob_login.status, 200,
            "backfilled host grant still logs in; {}",
            bob_login.body
        );
        assert!(
            json(&bob_login.body).get("token").is_some(),
            "{}",
            bob_login.body
        );
        let bob_grants = http(
            port,
            "GET",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(bob_grants.status, 200, "{}", bob_grants.body);
        let bob_host = json(&bob_grants.body)["grants"]
            .as_array()
            .and_then(|rows| {
                rows.iter().find(|g| {
                    g["subjectId"] == bob_id
                        && g["kind"] == "app"
                        && g["targetId"] == k2_core::skin::HOST_APP_ID
                })
            })
            .cloned()
            .expect("bob host grant");
        assert!(bob_host["roleId"].is_null(), "{}", bob_grants.body);
        assert_eq!(bob_host["scope"], "[]", "{}", bob_grants.body);
        let bob_host_id = bob_host["id"].as_str().expect("host grant id");
        let drop_host = http(
            port,
            "POST",
            &format!("/cli/skin/grants/delete?token={OWNER_TOKEN}"),
            Some(&serde_json::json!({ "id": bob_host_id }).to_string()),
        );
        assert_eq!(drop_host.status, 200, "{}", drop_host.body);
        let bob_denied = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"bob","password":"s3cret-horse"}"#),
        );
        let bob_wrong = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"bob","password":"nope"}"#),
        );
        assert_eq!(bob_denied.status, 401, "{}", bob_denied.body);
        assert_eq!(bob_wrong.status, 401, "{}", bob_wrong.body);
        assert_eq!(
            bob_denied.body.trim(),
            bob_wrong.body.trim(),
            "missing host grant must match a bad password: denied={} wrong={}",
            bob_denied.body,
            bob_wrong.body
        );
        assert_eq!(
            bob_denied.body.trim(),
            r#"{"error":"invalid username or password"}"#
        );
        assert!(!bob_denied.body.contains("bob"), "{}", bob_denied.body);
        assert!(!bob_denied.body.contains("grant"), "{}", bob_denied.body);

        let removed = http(
            port,
            "POST",
            &format!("/cli/skin/grants/delete?token={OWNER_TOKEN}"),
            Some(&serde_json::json!({ "id": grant_id }).to_string()),
        );
        assert_eq!(removed.status, 200, "{}", removed.body);
        assert_eq!(json(&removed.body)["success"], true, "{}", removed.body);

        let after = http(
            port,
            "GET",
            &format!("/cli/skin/grants?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(after.status, 200, "{}", after.body);
        let after_rows = json(&after.body)["grants"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !after_rows.iter().any(|g| g["id"] == grant_id),
            "revoked grant must be gone: {}",
            after.body
        );
        let roles = http(
            port,
            "GET",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            None,
        );
        assert_eq!(roles.status, 200, "{}", roles.body);
        let roles_v = json(&roles.body);
        assert!(
            roles_v["roles"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["name"] == "guest")),
            "revoke keeps the role: {}",
            roles.body
        );

        let ada_login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"ada","password":"s3cret-horse"}"#),
        );
        assert_eq!(
            ada_login.status, 200,
            "login after revoke still works; {}",
            ada_login.body
        );
    });
}

/// 0.46.5 (`k2 app grant role <id> --role <r>`): POST /cli/skin/grants/role
/// re-roles a login grant IN PLACE. The live session is kept (never
/// revoked) and rewritten to the new role's caps; owner tier like grant
/// add (POST-only, Member and agent refused, nothing changed).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_grant_role_rewrites_live_session_in_place() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let sales = format!("sales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, _dir) = seed_files_workspace(&sales);
        add_user(port, "dora");
        set_password(port, "dora", "s3cret-horse");
        for (name, caps) in [("reader", r#"["thread:read","files:read"]"#), ("talker", r#"["thread:read"]"#)] {
            let r = http(
                port,
                "POST",
                &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
                Some(&format!(r#"{{"name":"{name}","roomAccess":[{{"handle":"{sales}","caps":{caps}}}]}}"#)),
            );
            assert_eq!(r.status, 200, "role {name}: {}", r.body);
        }
        let assign = http(
            port,
            "POST",
            &format!("/cli/skin/roles/assign?token={OWNER_TOKEN}"),
            Some(r#"{"username":"dora","role":"talker"}"#),
        );
        assert_eq!(assign.status, 200, "{}", assign.body);
        let login = http(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"dora","password":"s3cret-horse"}"#),
        );
        assert_eq!(login.status, 200, "{}", login.body);
        let sess = json(&login.body)["token"].as_str().expect("token").to_string();
        let read_dir = || {
            http(
                port,
                "GET",
                &format!("/cli/fs/read-dir?token={sess}&workspace={sales}&path=."),
                None,
            )
        };
        assert_missing_cap(&read_dir(), "files:read");

        let grants = http(port, "GET", &format!("/cli/skin/grants?token={OWNER_TOKEN}"), None);
        assert_eq!(grants.status, 200, "{}", grants.body);
        let users = json(&http(port, "GET", &format!("/cli/skin/users?token={OWNER_TOKEN}"), None).body);
        let dora_id = users["users"]
            .as_array()
            .and_then(|rows| rows.iter().find(|u| u["username"] == "dora"))
            .and_then(|u| u["id"].as_str())
            .expect("dora id")
            .to_string();
        let grant_id = json(&grants.body)["grants"]
            .as_array()
            .and_then(|rows| {
                rows.iter().find(|g| {
                    g["subjectId"] == dora_id.as_str() && g["kind"] == "app" && g["targetId"] == k2_core::skin::HOST_APP_ID
                })
            })
            .and_then(|g| g["id"].as_str())
            .expect("dora's login grant")
            .to_string();
        let body = serde_json::json!({ "id": grant_id, "role": "reader" }).to_string();

        let get = http(port, "GET", &format!("/cli/skin/grants/role?token={OWNER_TOKEN}"), None);
        assert_eq!(get.status, 405, "POST only; {}", get.body);
        let member = provision_role(port, "rolemember", "hunter2-strong-9", "member");
        let by_member = http(port, "POST", &format!("/cli/skin/grants/role?token={member}"), Some(&body));
        assert_eq!(by_member.status, 403, "{}", by_member.body);
        let hook = mint_scoped_hook_for(&sales_id);
        let on = set_agents_manage_skin(port, &sales_id, 1);
        assert_eq!(on.status, 200, "{}", on.body);
        let by_agent = http(port, "POST", &format!("/cli/skin/grants/role?token={hook}"), Some(&body));
        assert_eq!(by_agent.status, 403, "an agent never re-roles a login grant; {}", by_agent.body);
        assert_missing_cap(&read_dir(), "files:read");

        let re = http(port, "POST", &format!("/cli/skin/grants/role?token={OWNER_TOKEN}"), Some(&body));
        assert_eq!(re.status, 200, "{}", re.body);
        let rv = json(&re.body);
        assert_eq!(rv["id"], grant_id.as_str(), "same grant row: {}", re.body);
        assert_eq!(rv["changed"], true, "{}", re.body);
        assert_eq!(rv["actor"], "owner-token", "{}", re.body);
        let fs = read_dir();
        assert_eq!(fs.status, 200, "the SAME live session now has the new role's files:read; {}", fs.body);

        let again = http(port, "POST", &format!("/cli/skin/grants/role?token={OWNER_TOKEN}"), Some(&body));
        assert_eq!(again.status, 200, "{}", again.body);
        assert_eq!(json(&again.body)["changed"], false, "{}", again.body);

        let bad = http(
            port,
            "POST",
            &format!("/cli/skin/grants/role?token={OWNER_TOKEN}"),
            Some(&serde_json::json!({ "id": grant_id, "role": "no-such-role" }).to_string()),
        );
        assert_eq!(bad.status, 400, "{}", bad.body);
        assert!(bad.body.contains("unknown skin role"), "{}", bad.body);
        assert_eq!(read_dir().status, 200, "a refusal changes nothing");

        let back = http(
            port,
            "POST",
            &format!("/cli/skin/grants/role?token={OWNER_TOKEN}"),
            Some(&serde_json::json!({ "id": grant_id, "role": "talker" }).to_string()),
        );
        assert_eq!(back.status, 200, "{}", back.body);
        assert_missing_cap(&read_dir(), "files:read");
        let users = json(&http(port, "GET", &format!("/cli/skin/users?token={OWNER_TOKEN}"), None).body);
        let dora = users["users"]
            .as_array()
            .and_then(|rows| rows.iter().find(|u| u["username"] == "dora"))
            .cloned()
            .expect("dora");
        assert_eq!(dora["roleName"], "talker", "box login shadow column follows: {dora}");
    });
}

/// 0.46.5 item 13 (Agent Acme Vanilla): an App-only guest on a rooms scope
/// (the shape `k2 app user add <app> <name> --test --room <h>` makes) given
/// a role with `k2 app user role` (POST /cli/skin/roles/assign) gets the
/// role's caps at login: the role goes on its App login's grant, not only
/// on the user row (before: `user list` named the role, roomAccess stayed
/// thread:read/thread:post).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_user_role_on_app_rooms_guest_gives_the_roles_caps() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let sales = format!("sales{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (sales_id, _dir) = seed_files_workspace(&sales);
        let app = seed_app(&sales_id, "rocore");
        let add = http(
            port,
            "POST",
            &format!("/cli/skin/users?token={OWNER_TOKEN}"),
            Some(&serde_json::json!({"username": "zz-rtest", "app": app}).to_string()),
        );
        assert_eq!(add.status, 200, "App-only guest; {}", add.body);
        set_password(port, "zz-rtest", "s3cret-horse");
        let rooms = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&serde_json::json!({"username": "zz-rtest", "app": app, "rooms": [sales]}).to_string()),
        );
        assert_eq!(rooms.status, 200, "{}", rooms.body);
        let role = http(
            port,
            "POST",
            &format!("/cli/skin/roles?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"name":"rtest-files","appId":"{app}","roomAccess":[{{"handle":"{sales}","caps":["thread:read","thread:post","files:read"]}}]}}"#)),
        );
        assert_eq!(role.status, 200, "{}", role.body);
        let login_caps = |label: &str| -> Vec<String> {
            let r = http(
                port,
                "POST",
                "/cli/skin/login",
                Some(&serde_json::json!({"username": "zz-rtest", "password": "s3cret-horse", "app": app}).to_string()),
            );
            assert_eq!(r.status, 200, "{label}: {}", r.body);
            json(&r.body)["roomAccess"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["handle"] == sales.as_str()))
                .and_then(|row| row["caps"].as_array())
                .map(|c| c.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                .unwrap_or_else(|| panic!("{label}: no roomAccess row for {sales}: {}", r.body))
        };
        let before = login_caps("rooms scope");
        assert!(!before.contains(&"files:read".to_string()), "Thread-only before: {before:?}");

        let assign = http(
            port,
            "POST",
            &format!("/cli/skin/roles/assign?token={OWNER_TOKEN}"),
            Some(r#"{"username":"zz-rtest","role":"rtest-files"}"#),
        );
        assert_eq!(assign.status, 200, "{}", assign.body);
        assert_eq!(json(&assign.body)["roleName"], "rtest-files", "{}", assign.body);
        let after = login_caps("after k2 app user role");
        assert!(after.contains(&"files:read".to_string()), "the role's caps at login: {after:?}");

        let grants = json(&http(port, "GET", &format!("/cli/skin/grants?token={OWNER_TOKEN}"), None).body);
        let g = grants["grants"]
            .as_array()
            .and_then(|rows| rows.iter().find(|g| g["targetId"] == app.as_str()))
            .cloned()
            .expect("the App login grant");
        assert!(g["roleId"].as_str().is_some() && g["scope"].is_null(), "a role, not rooms: {g}");
    });
}

fn assert_skin_rate_limited(r: &Resp, what: &str) {
    assert_eq!(
        r.status, 429,
        "{what} must 429; headers={} body={}",
        r.headers, r.body
    );
    assert_eq!(r.body, r#"{"error":"rate_limited"}"#, "{what}");
    assert_eq!(
        r.headers
            .lines()
            .find_map(|l| {
                let (n, v) = l.split_once(':')?;
                if n.trim().eq_ignore_ascii_case("Retry-After") {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
            .as_deref(),
        Some("300"),
        "{what} Retry-After"
    );
}

/// Failed App sign-ins for `username` inside the lockout window, from
/// every client (the sign-in ledger, 0.46.20).
fn skin_lockout_failed_count(username: &str) -> i64 {
    k2_core::signin_guard::account_count(k2_core::signin_guard::Door::App, username) as i64
}

// ─────────────────────────────────────────────────────────────────────
// Per-IP skin login delay (5 / 300s). Separate bucket from Connect.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_sixth_login_with_forwarded_ip_is_429() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let ip = "1.2.3.4";
        for i in 1..=5 {
            let user = format!("skthrot{i}");
            let r = http_host_ex(
                port,
                "POST",
                "/cli/skin/login",
                Some(&format!(r#"{{"username":"{user}","password":"WRONG"}}"#)),
                "127.0.0.1",
                &format!("X-Forwarded-For: {ip}"),
            );
            assert_eq!(r.status, 401, "attempt {i}; body={}", r.body);
            assert_eq!(
                r.body.trim(),
                r#"{"error":"invalid username or password"}"#,
                "generic 401 body unchanged; attempt {i}: {}",
                r.body
            );
            assert_eq!(
                skin_lockout_failed_count(&user),
                1,
                "attempt {i} counted as a username fail"
            );
        }
        let r = http_host_ex(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"skthrot6","password":"WRONG"}"#),
            "127.0.0.1",
            &format!("X-Forwarded-For: {ip}"),
        );
        assert_skin_rate_limited(&r, "6th skin login with X-Forwarded-For 1.2.3.4");
        assert_eq!(
            skin_lockout_failed_count("skthrot6"),
            0,
            "6th must not count toward the sign-in lockout"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_loopback_sixth_login_without_forwarded_header_is_not_429() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let body = r#"{"username":"skloop","password":"WRONG"}"#;
        for i in 1..=6 {
            let r = http(port, "POST", "/cli/skin/login", Some(body));
            assert_ne!(
                r.status, 429,
                "loopback skin attempt {i} must not 429; body={}",
                r.body
            );
            if i <= 4 {
                assert_eq!(r.status, 401, "loopback skin attempt {i}; body={}", r.body);
                assert_eq!(
                    r.body.trim(),
                    r#"{"error":"invalid username or password"}"#,
                    "generic 401 body unchanged; attempt {i}: {}",
                    r.body
                );
            } else {
                // 0.46.20: the fifth wrong password locks (5 per name and
                // client in 15 min) and answers 423 `locked` (for any
                // presented name, so it is no username oracle).
                assert_eq!(r.status, 423, "locked attempt {i}; body={}", r.body);
                assert!(r.body.contains(r#""error":"locked""#), "{}", r.body);
            }
        }
    });
}

// ─────────────────────────────────────────────────────────────────────
// LM1 (prd-lan-mode-toggle-tls-docs-v1 §11) — skin login throttle keys.
// ─────────────────────────────────────────────────────────────────────

/// Seconds left on any live App sign-in lock of `username` (the sign-in
/// ledger, 0.46.20).
fn skin_locked_until(username: &str) -> Option<i64> {
    k2_core::signin_guard::account_lock_secs(k2_core::signin_guard::Door::App, username)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_skin_login_forged_forwarded_headers_create_no_bucket() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let tunnel = daemon.tunnel_port;
        // Same forged client IP well past the per-IP limit: no 429.
        for i in 1..=(k2_daemon::login_throttle::LIMIT + 2) {
            let r = http_host_ex(
                tunnel,
                "POST",
                "/cli/skin/login",
                Some(&format!(r#"{{"username":"lmsame{i}","password":"WRONG"}}"#)),
                "127.0.0.1",
                "CF-Connecting-IP: 203.0.113.7\r\nX-Forwarded-For: 203.0.113.7\r\n",
            );
            assert_eq!(r.status, 401, "tunnel skin attempt {i}; body={}", r.body);
        }
        // Rotating forged client IPs: still no bucket created.
        for i in 1..=10 {
            let r = http_host_ex(
                tunnel,
                "POST",
                "/cli/skin/login",
                Some(&format!(r#"{{"username":"lmrot{i}","password":"WRONG"}}"#)),
                "127.0.0.1",
                &format!("CF-Connecting-IP: 198.18.0.{i}\r\nX-Forwarded-For: 198.18.1.{i}\r\n"),
            );
            assert_eq!(r.status, 401, "tunnel skin rotating attempt {i}; body={}", r.body);
        }
        assert_eq!(
            daemon.login_limiter.tracked_keys(),
            (0, 0),
            "forged headers on the tunnel must not create throttle buckets"
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tunnel_skin_login_still_locks_username_after_five_failures() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let tunnel = daemon.tunnel_port;
        let handle = format!("lmlock{}", &uuid::Uuid::new_v4().to_string()[..8]);
        seed_thread_addr(&handle);
        add_user(port, "lockguest");
        let rooms = http(
            port,
            "POST",
            &format!("/cli/skin/users/rooms?token={OWNER_TOKEN}"),
            Some(&format!(r#"{{"username":"lockguest","rooms":["{handle}"]}}"#)),
        );
        assert_eq!(rooms.status, 200, "rooms; {}", rooms.body);
        set_password(port, "lockguest", "s3cret-horse");
        let good = r#"{"username":"lockguest","password":"s3cret-horse"}"#;
        let bad = r#"{"username":"lockguest","password":"WRONG"}"#;

        let ok = http_host_ex(tunnel, "POST", "/cli/skin/login", Some(good), "127.0.0.1", "");
        assert_eq!(ok.status, 200, "correct password over the tunnel; body={}", ok.body);
        // A forged X-Forwarded-For per try never makes a fresh client: the
        // tunnel has no vouched address here, so all five count together.
        for i in 1..=5 {
            let r = http_host_ex(
                tunnel,
                "POST",
                "/cli/skin/login",
                Some(bad),
                "127.0.0.1",
                &format!("X-Forwarded-For: 198.18.2.{i}\r\n"),
            );
            let want = if i < 5 { 401 } else { 423 };
            assert_eq!(r.status, want, "wrong password {i}; body={}", r.body);
        }
        assert!(
            skin_locked_until("lockguest").is_some(),
            "five failures over the tunnel must lock the username"
        );
        let locked = http_host_ex(tunnel, "POST", "/cli/skin/login", Some(good), "127.0.0.1", "");
        assert_eq!(locked.status, 423, "locked username refuses the right password; body={}", locked.body);
        assert!(locked.body.contains(r#""error":"locked""#), "{}", locked.body);
        assert!(!locked.body.contains("k2skn_"), "{}", locked.body);
        let locked_lo = http(port, "POST", "/cli/skin/login", Some(good));
        assert_eq!(
            locked_lo.status, 423,
            "the username lockout applies on loopback too; body={}",
            locked_lo.body
        );
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn loopback_skin_login_keys_on_rightmost_forwarded_hop_never_cf_header() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        for i in 1..=5 {
            let r = http_host_ex(
                port,
                "POST",
                "/cli/skin/login",
                Some(&format!(r#"{{"username":"lmrm{i}","password":"WRONG"}}"#)),
                "127.0.0.1",
                &format!("X-Forwarded-For: 203.0.113.{i}, 1.2.3.5"),
            );
            assert_eq!(r.status, 401, "attempt {i}; body={}", r.body);
        }
        let r = http_host_ex(
            port,
            "POST",
            "/cli/skin/login",
            Some(r#"{"username":"lmrm6","password":"WRONG"}"#),
            "127.0.0.1",
            "X-Forwarded-For: 203.0.113.99, 1.2.3.5",
        );
        assert_skin_rate_limited(&r, "6th skin login from proxy hop 1.2.3.5 (left hops rotated)");

        daemon.login_limiter.reset();
        for i in 1..=(k2_daemon::login_throttle::LIMIT + 1) {
            let r = http_host_ex(
                port,
                "POST",
                "/cli/skin/login",
                Some(&format!(r#"{{"username":"lmcf{i}","password":"WRONG"}}"#)),
                "127.0.0.1",
                "CF-Connecting-IP: 1.2.3.6",
            );
            assert_eq!(r.status, 401, "CF-Connecting-IP never keys the bucket; attempt {i}; body={}", r.body);
        }
        assert_eq!(daemon.login_limiter.tracked_keys(), (0, 0));
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_guest_binary_create_copy_move_and_pin_find_only() {
    let _g = lock();
    with_temp_home(|| {
        v2_session_map::clear_for_tests();
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let docs = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let anna = format!("anna{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (docs_id, docs_dir) = seed_files_workspace(&docs);
        let (_anna_id, anna_dir) = seed_files_workspace(&anna);
        std::fs::write(docs_dir.join("doc.pdf"), b"%PDF-1.4 skin-bin\n").expect("pdf");
        add_user(port, "bob");

        let (_id, rw_tok) = mint(
            port,
            "guest-bin",
            &["files:read", "files:write", "thread:read"],
            &[&docs],
        );
        let (_id, read_tok) = mint(port, "guest-read-only", &["files:read"], &[&docs]);

        let bin_docs = http(
            port,
            "GET",
            &format!("/cli/fs/read-binary?token={rw_tok}&workspace={docs}&path=doc.pdf"),
            None,
        );
        assert_eq!(bin_docs.status, 200, "binary docs; {}", bin_docs.body);
        let b64 = json(&bin_docs.body)["base64"]
            .as_str()
            .expect("base64")
            .to_string();
        assert!(!b64.is_empty(), "{}", bin_docs.body);

        let range = http(
            port,
            "GET",
            &format!(
                "/cli/fs/read-range?token={rw_tok}&workspace={docs}&path=doc.pdf&offset=0&len=8"
            ),
            None,
        );
        assert_eq!(range.status, 200, "range docs; {}", range.body);
        let rv = json(&range.body);
        assert!(rv["base64"].as_str().is_some(), "{}", range.body);
        assert_eq!(rv["len"].as_u64(), Some(8), "{}", range.body);
        assert!(rv["size"].as_u64().unwrap_or(0) >= 8, "{}", range.body);
        assert_eq!(rv["eof"].as_bool(), Some(false), "{}", range.body);

        let bin_anna = http(
            port,
            "GET",
            &format!("/cli/fs/read-binary?token={rw_tok}&workspace={anna}&path=README.md"),
            None,
        );
        assert_skin_room(&bin_anna);

        let no_read = http(
            port,
            "GET",
            &format!("/cli/fs/read-binary?token={read_tok}&workspace={docs}&path=doc.pdf"),
            None,
        );
        assert_eq!(
            no_read.status, 200,
            "read-only still reads; {}",
            no_read.body
        );

        let upload_denied = http(
            port,
            "POST",
            &format!("/cli/fs/upload-binary?token={read_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","dir":".","filename":"x.bin","base64":"{b64}"}}"#
            )),
        );
        assert_missing_cap(&upload_denied, "files:write");

        let upload = http(
            port,
            "POST",
            &format!("/cli/fs/upload-binary?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","dir":".","filename":"up.pdf","base64":"{b64}"}}"#
            )),
        );
        assert_eq!(upload.status, 200, "upload; {}", upload.body);
        let upload_json = json(&upload.body);
        let up_path = upload_json["path"].as_str().expect("path").to_string();
        assert!(
            !up_path.starts_with('/'),
            "skin upload path must be relative; {}",
            upload.body
        );
        assert!(docs_dir.join(&up_path).is_file(), "uploaded on disk");

        let jail_up = http(
            port,
            "POST",
            &format!("/cli/fs/upload-binary?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","dir":"../","filename":"x.bin","base64":"{b64}"}}"#
            )),
        );
        assert!(
            jail_up.status == 400 || jail_up.status == 403,
            "jail upload dir; {}",
            jail_up.body
        );

        let create = http(
            port,
            "POST",
            &format!("/cli/fs/create?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","path":"inbox","is_directory":true}}"#
            )),
        );
        assert_eq!(create.status, 200, "create; {}", create.body);
        assert!(docs_dir.join("inbox").is_dir());

        let copy = http(
            port,
            "POST",
            &format!("/cli/fs/copy?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","sources":["doc.pdf"],"destination":"inbox"}}"#
            )),
        );
        assert_eq!(copy.status, 200, "copy; {}", copy.body);
        assert!(docs_dir.join("inbox/doc.pdf").is_file());

        let mov = http(
            port,
            "POST",
            &format!("/cli/fs/move?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","sources":["{up_path}"],"destination":"inbox"}}"#
            )),
        );
        assert_eq!(mov.status, 200, "move; {}", mov.body);
        assert!(docs_dir.join(format!("inbox/{up_path}")).is_file());
        assert!(!docs_dir.join(&up_path).exists());

        let outside = std::env::temp_dir().join(format!(
            "k2-skin-bin-outside-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::write(&outside, b"untouched\n").expect("outside");
        k2_core::test_env::symlink(&outside, docs_dir.join("link.bin")).expect("symlink");
        let f23 = http(
            port,
            "POST",
            &format!("/cli/fs/upload-binary?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","dir":".","filename":"link.bin","base64":"{b64}"}}"#
            )),
        );
        // collision-free rename may sidestep the symlink leaf; create into the
        // symlink path via write-shaped create/copy destination is the F23 door.
        let f23_create = http(
            port,
            "POST",
            &format!("/cli/fs/create?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{docs}","path":"link.bin","is_directory":false}}"#
            )),
        );
        assert_eq!(
            f23_create.status, 400,
            "F23 symlink create; {}",
            f23_create.body
        );
        assert_eq!(
            std::fs::read_to_string(&outside).expect("outside intact"),
            "untouched\n"
        );
        let _ = f23;

        let anna_write = http(
            port,
            "POST",
            &format!("/cli/fs/create?token={rw_tok}"),
            Some(&format!(
                r#"{{"workspace":"{anna}","path":"nope.txt","is_directory":false}}"#
            )),
        );
        assert_skin_room(&anna_write);

        let pin_none = http(
            port,
            "POST",
            &format!("/cli/workspace/ensure-pinned-chat?token={rw_tok}"),
            Some(&format!(r#"{{"workspace":"{docs}"}}"#)),
        );
        assert_eq!(pin_none.status, 404, "find-only none; {}", pin_none.body);
        assert!(
            pin_none.body.contains("no live pinned chat"),
            "{}",
            pin_none.body
        );

        let force = http(
            port,
            "POST",
            &format!("/cli/workspace/ensure-pinned-chat?token={rw_tok}"),
            Some(&format!(r#"{{"workspace":"{docs}","forceRespawn":true}}"#)),
        );
        assert_eq!(force.status, 400, "forceRespawn; {}", force.body);

        let abs_project = http(
            port,
            "POST",
            &format!("/cli/workspace/ensure-pinned-chat?token={rw_tok}"),
            Some(&serde_json::json!({"project": docs_dir.display().to_string()}).to_string()),
        );
        assert_eq!(
            abs_project.status, 400,
            "skin must not take abs project; {}",
            abs_project.body
        );

        let key = canonical_key_for(&docs_id);
        let cfg = DaemonPtyConfig {
            cols: 80,
            rows: 24,
            cwd: Some(docs_dir.clone()),
            program: None,
            ..DaemonPtyConfig::default()
        };
        let live = DaemonPtySession::spawn(cfg).expect("plant live PTY");
        v2_session_map::register(key.clone(), std::sync::Arc::clone(&live));

        let pin_live = http(
            port,
            "POST",
            &format!("/cli/workspace/ensure-pinned-chat?token={rw_tok}"),
            Some(&format!(r#"{{"workspace":"{docs}"}}"#)),
        );
        assert_eq!(pin_live.status, 200, "find-only live; {}", pin_live.body);
        let pv = json(&pin_live.body);
        let expected_sid = live.session_id.to_string();
        assert_eq!(
            pv["sessionId"].as_str(),
            Some(expected_sid.as_str()),
            "{}",
            pin_live.body
        );
        assert_eq!(pv["reused"].as_bool(), Some(true), "{}", pin_live.body);

        let pin_anna = http(
            port,
            "POST",
            &format!("/cli/workspace/ensure-pinned-chat?token={rw_tok}"),
            Some(&format!(r#"{{"workspace":"{anna}"}}"#)),
        );
        assert_skin_room(&pin_anna);

        let info = http(port, "GET", &format!("/cli/fs/info?token={rw_tok}"), None);
        assert_eq!(
            info.status, 403,
            "info still closed on daemon; {}",
            info.body
        );
        let delete = http(
            port,
            "POST",
            &format!("/cli/fs/delete?token={rw_tok}"),
            Some(&format!(r#"{{"paths":["doc.pdf"]}}"#)),
        );
        assert_eq!(
            delete.status, 403,
            "delete still closed for skin; {}",
            delete.body
        );

        v2_session_map::unregister(&key);
        live.kill();
        v2_session_map::clear_for_tests();
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&docs_dir);
        let _ = std::fs::remove_dir_all(&anna_dir);
    });
}

// ── App guest resumable upload (POST /cli/fs/upload-chunk) ─────────────

fn b64(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// One guest chunk request. `extra` is spliced into the JSON object.
fn guest_chunk(port: u16, tok: &str, ws: &str, dir: &str, id: &str, extra: &str) -> Resp {
    http(
        port,
        "POST",
        &format!("/cli/fs/upload-chunk?token={tok}"),
        Some(&format!(
            r#"{{"workspace":"{ws}","dir":"{dir}","filename":"big.bin","upload_id":"{id}",{extra}}}"#
        )),
    )
}

fn guest_parts_in(dir: &std::path::Path) -> Vec<String> {
    match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .map(|e| e.expect("dir entry").file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(".k2-upload-g-"))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => panic!("read_dir {}: {e}", dir.display()),
    }
}

/// Raw POST with a claimed Content-Length and a short body, then a
/// half-close; returns the status + body the daemon answered.
fn post_claimed(port: u16, path_and_query: &str, claimed: usize, body: &[u8]) -> Resp {
    let mut stream = StdTcpStream::connect(("127.0.0.1", port)).expect("connect to test daemon");
    stream
        .set_read_timeout(Some(Duration::from_secs(15)))
        .expect("set read timeout");
    let head = format!(
        "POST {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {claimed}\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).expect("write head");
    stream.write_all(body).expect("write body");
    stream
        .shutdown(std::net::Shutdown::Write)
        .expect("half-close");
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset => break,
            Err(e) => panic!("read response: {e:?}"),
        }
    }
    let (status, body, _) = try_parse(&raw)
        .unwrap_or_else(|| panic!("no HTTP response: {:?}", String::from_utf8_lossy(&raw)));
    Resp {
        status,
        body,
        headers: headers_of(&raw),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn skin_guest_upload_chunk_jailed_resumable_and_bound_to_the_guest() {
    let _g = lock();
    with_temp_home(|| {
        let daemon = futures_block(test_harness::start(OWNER_TOKEN));
        let port = daemon.port;
        let docs = format!("docs{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let anna = format!("anna{}", &uuid::Uuid::new_v4().to_string()[..8]);
        let (_docs_id, docs_dir) = seed_files_workspace(&docs);
        let (_anna_id, anna_dir) = seed_files_workspace(&anna);
        let docs_root = dunce::canonicalize(&docs_dir).expect("canon docs");
        add_user(port, "bob");
        let (_id, alice) = mint(port, "guest-alice", &["files:read", "files:write"], &[&docs]);
        let (_id, mallory) = mint(port, "guest-mallory", &["files:read", "files:write"], &[&docs]);
        let (_id, reader) = mint(port, "guest-reader", &["files:read"], &[&docs]);

        // ── happy path: three chunks, status/resume, final rename ──
        let st0 = guest_chunk(port, &alice, &docs, "in/box", "u1", r#""status":true"#);
        assert_eq!(st0.status, 200, "status before start; {}", st0.body);
        assert_eq!(json(&st0.body)["received"].as_u64(), Some(0), "{}", st0.body);
        assert!(!docs_dir.join("in").exists(), "status must not create folders");

        let c0 = guest_chunk(
            port,
            &alice,
            &docs,
            "in/box",
            "u1",
            &format!(r#""offset":0,"base64":"{}","is_last":false,"total_bytes":10"#, b64(b"AAAA")),
        );
        assert_eq!(c0.status, 200, "chunk 0; {}", c0.body);
        let v0 = json(&c0.body);
        assert_eq!(v0["received"].as_u64(), Some(4), "{}", c0.body);
        assert_eq!(v0["done"].as_bool(), Some(false), "{}", c0.body);
        let box_dir = docs_root.join("in").join("box"); // the native spelling the ledger records
        assert!(box_dir.is_dir(), "dir created inside the room");
        assert!(!box_dir.join("big.bin").exists(), "not published mid-upload");
        let parts = guest_parts_in(&box_dir);
        assert_eq!(parts.len(), 1, "one hidden part: {parts:?}");
        // The ledger knows the part (abandoned-part sweep).
        let ledger = k2_core::fs_guest_upload::ledger_dir();
        let markers: Vec<_> = std::fs::read_dir(&ledger)
            .expect("ledger dir under temp HOME")
            .map(|e| e.expect("marker").path())
            .collect();
        assert_eq!(markers.len(), 1, "{markers:?}");
        assert_eq!(
            std::fs::read_to_string(&markers[0]).expect("marker"),
            box_dir.join(&parts[0]).to_string_lossy()
        );

        // Resume: status says 4, a wrong offset says where to resume.
        let st1 = guest_chunk(port, &alice, &docs, "in/box", "u1", r#""status":true"#);
        assert_eq!(json(&st1.body)["received"].as_u64(), Some(4), "{}", st1.body);
        let gap = guest_chunk(
            port,
            &alice,
            &docs,
            "in/box",
            "u1",
            &format!(r#""offset":7,"base64":"{}","is_last":false"#, b64(b"X")),
        );
        assert_eq!(gap.status, 409, "gap; {}", gap.body);
        let gv = json(&gap.body);
        assert_eq!(gv["error"].as_str(), Some("offset_mismatch"), "{}", gap.body);
        assert_eq!(gv["expected"].as_u64(), Some(4), "{}", gap.body);

        // ── another guest cannot append to or read the progress of u1 ──
        let evil = guest_chunk(
            port,
            &mallory,
            &docs,
            "in/box",
            "u1",
            &format!(r#""offset":4,"base64":"{}","is_last":true"#, b64(b"EVIL")),
        );
        assert_eq!(evil.status, 409, "other guest append; {}", evil.body);
        assert_eq!(json(&evil.body)["expected"].as_u64(), Some(0), "{}", evil.body);
        let evil_st = guest_chunk(port, &mallory, &docs, "in/box", "u1", r#""status":true"#);
        assert_eq!(json(&evil_st.body)["received"].as_u64(), Some(0), "{}", evil_st.body);
        assert!(!box_dir.join("big.bin").exists(), "nothing published by the other guest");

        let c1 = guest_chunk(
            port,
            &alice,
            &docs,
            "in/box",
            "u1",
            &format!(r#""offset":4,"base64":"{}","is_last":false"#, b64(b"BBBB")),
        );
        assert_eq!(c1.status, 200, "chunk 1; {}", c1.body);
        assert_eq!(json(&c1.body)["received"].as_u64(), Some(8), "{}", c1.body);
        let c2 = guest_chunk(
            port,
            &alice,
            &docs,
            "in/box",
            "u1",
            &format!(r#""offset":8,"base64":"{}","is_last":true"#, b64(b"CC")),
        );
        assert_eq!(c2.status, 200, "final chunk; {}", c2.body);
        let v2 = json(&c2.body);
        assert_eq!(v2["done"].as_bool(), Some(true), "{}", c2.body);
        assert_eq!(v2["path"].as_str(), Some("in/box/big.bin"), "room-relative; {}", c2.body);
        assert_eq!(
            std::fs::read(box_dir.join("big.bin")).expect("published"),
            b"AAAABBBBCC"
        );
        assert!(guest_parts_in(&box_dir).is_empty(), "part gone after publish");
        let left = std::fs::read_dir(&ledger).expect("ledger").count();
        assert_eq!(left, 0, "ledger marker cleared after publish");

        // A second upload to the same name never replaces the first.
        let again = guest_chunk(
            port,
            &alice,
            &docs,
            "in/box",
            "u2",
            &format!(r#""offset":0,"base64":"{}","is_last":true"#, b64(b"second")),
        );
        assert_eq!(again.status, 200, "second upload; {}", again.body);
        assert_eq!(
            json(&again.body)["path"].as_str(),
            Some("in/box/big (1).bin"),
            "{}",
            again.body
        );
        assert_eq!(
            std::fs::read(box_dir.join("big.bin")).expect("first kept"),
            b"AAAABBBBCC"
        );

        // ── caps and rooms ──
        let no_write = guest_chunk(
            port,
            &reader,
            &docs,
            ".",
            "r1",
            &format!(r#""offset":0,"base64":"{}","is_last":true"#, b64(b"x")),
        );
        assert_missing_cap(&no_write, "files:write");
        let other_room = guest_chunk(
            port,
            &alice,
            &anna,
            ".",
            "a1",
            &format!(r#""offset":0,"base64":"{}","is_last":true"#, b64(b"x")),
        );
        assert_skin_room(&other_room);
        assert!(!anna_dir.join("big.bin").exists());

        // ── path escapes ──
        let outside = std::env::temp_dir().join(format!(
            "k2-skin-chunk-outside-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&outside).expect("outside dir");
        let chunk_x = format!(r#""offset":0,"base64":"{}","is_last":true"#, b64(b"x"));
        for bad in ["../", "..", "in/../../", "/tmp", outside.to_str().expect("utf8")] {
            let r = guest_chunk(port, &alice, &docs, bad, "esc", &chunk_x);
            assert_eq!(r.status, 400, "escape dir {bad:?}; {}", r.body);
        }
        // A symlinked folder that points out of the room: refused as the
        // destination, and as a middle component (nothing made outside).
        k2_core::test_env::symlink(&outside, docs_dir.join("out")).expect("symlink out");
        let leaf = guest_chunk(port, &alice, &docs, "out", "esc", &chunk_x);
        assert_eq!(leaf.status, 400, "symlinked dir leaf; {}", leaf.body);
        let mid = guest_chunk(port, &alice, &docs, "out/sub", "esc", &chunk_x);
        assert_eq!(mid.status, 400, "symlinked middle dir; {}", mid.body);
        assert!(!outside.join("sub").exists(), "no folder created outside the room");
        assert!(!outside.join("big.bin").exists(), "no file written outside the room");
        // A symlink sitting at the final name is never written through.
        let victim = outside.join("victim.txt");
        std::fs::write(&victim, b"untouched").expect("victim");
        k2_core::test_env::symlink(&victim, docs_dir.join("big.bin")).expect("symlink leaf");
        let through = guest_chunk(port, &alice, &docs, ".", "leaf", &chunk_x);
        assert_eq!(through.status, 200, "publishes beside the symlink; {}", through.body);
        assert_eq!(json(&through.body)["path"].as_str(), Some("big (1).bin"), "{}", through.body);
        assert_eq!(std::fs::read(&victim).expect("victim"), b"untouched");
        // Heartbeats area stays closed.
        let hb = guest_chunk(port, &alice, &docs, ".k2/heartbeats/x", "hb", &chunk_x);
        assert_eq!(hb.status, 403, "heartbeats area; {}", hb.body);

        // ── size: one chunk max, body capped before it is read ──
        let big = vec![b'z'; 16 * 1024 * 1024 + 1];
        let over = guest_chunk(
            port,
            &alice,
            &docs,
            ".",
            "big",
            &format!(r#""offset":0,"base64":"{}","is_last":true"#, b64(&big)),
        );
        assert_eq!(over.status, 413, "decoded chunk over 16 MiB; {}", &over.body[..over.body.len().min(300)]);
        let huge = post_claimed(
            port,
            &format!("/cli/fs/upload-chunk?token={alice}"),
            k2_core::fs_guest_upload::MAX_UPLOAD_CHUNK_BODY + 1,
            br#"{"workspace":"#,
        );
        assert_eq!(huge.status, 413, "claimed body over the cap; {}", huge.body);
        assert_eq!(json(&huge.body)["error"].as_str(), Some("too_large"), "{}", huge.body);

        // ── owner path unchanged: absolute dir, `.part` keyed on the id ──
        let owner_dir = docs_root.join("owner-drop");
        let owner = http(
            port,
            "POST",
            &format!("/cli/fs/upload-chunk?token={OWNER_TOKEN}"),
            Some(
                &serde_json::json!({
                    "upload_id": "o1",
                    "dir": owner_dir.display().to_string(),
                    "filename": "o.bin",
                    "offset": 0,
                    "base64": b64(b"owner"),
                    "is_last": true
                })
                .to_string(),
            ),
        );
        assert_eq!(owner.status, 200, "owner upload; {}", owner.body);
        let ov = json(&owner.body);
        assert_eq!(ov["done"].as_bool(), Some(true), "{}", owner.body);
        assert_eq!(
            ov["path"].as_str(),
            Some(owner_dir.join("o.bin").to_string_lossy().as_ref()),
            "owner gets the absolute path; {}",
            owner.body
        );
        let owner_gap = http(
            port,
            "POST",
            &format!("/cli/fs/upload-chunk?token={OWNER_TOKEN}"),
            Some(
                &serde_json::json!({
                    "upload_id": "o2",
                    "dir": owner_dir.display().to_string(),
                    "filename": "o.bin",
                    "offset": 5,
                    "base64": b64(b"x"),
                    "is_last": false
                })
                .to_string(),
            ),
        );
        assert_eq!(owner_gap.status, 400, "owner out-of-order stays 400; {}", owner_gap.body);
        assert!(!owner_gap.body.contains("invalid JSON body"), "refused for the gap, not the body; {}", owner_gap.body);
        let no_token = http(port, "POST", "/cli/fs/upload-chunk", Some("{}"));
        assert_eq!(no_token.status, 403, "no token; {}", no_token.body);

        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(&docs_dir);
        let _ = std::fs::remove_dir_all(&anna_dir);
    });
}
