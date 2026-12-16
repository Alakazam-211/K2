//! Official skin gateway helper (`k2-daemon --skin-gateway`).
//!
//! Child of k2-daemon (`kind=skin`). Serves static UI + HttpOnly cookie
//! on this origin + allowlisted Thread proxy. Holds `k2skn_` in **this
//! process memory only**. Never binds inside the parent daemon.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use k2_core::frame_policy::FramePolicy;

/// Session cookie on a loopback / plain-http dev origin (no `Secure`).
pub const COOKIE_NAME: &str = "k2_skin_ui";
/// Session cookie whenever it is `Secure` (S24-14, SR14): `__Host-` named,
/// so the browser keeps it host-only, `Path=/`, `Secure`, with no `Domain`.
/// Sids live in this helper's memory only, so a restarted helper had no
/// sessions to keep: the rename costs nobody a login.
pub const SECURE_COOKIE_NAME: &str = "__Host-k2_skin_ui";

/// The cookie this request's scheme uses ([`request_is_secure`]).
pub fn cookie_name(secure: bool) -> &'static str {
    if secure {
        SECURE_COOKIE_NAME
    } else {
        COOKIE_NAME
    }
}
pub const GATEWAY_FORBIDDEN_JSON: &str = r#"{"error":"not allowed"}"#;
/// 403 body for a state-changing request or socket that came from another
/// origin (security-review-app-cookie-csrf-v1 §6 option 1). Written before
/// the session lookup and before any upstream connect.
pub const CROSS_ORIGIN_REFUSED_JSON: &str =
    r#"{"error":"cross-origin request refused","code":"cross_origin_refused"}"#;
const LOGIN_HTML: &str = include_str!("login.html");

/// The bundled pages in this build's brand (names, and the terms line on
/// the sign-in page).
mod brand_pages;
const RESET_HTML: &str = include_str!("reset.html");
/// K2's own set-password page (agent-app-users): the owner's reset links
/// land here. Served from these bundled bytes only, never from a skin
/// `--root` or an App, on the gateway and by the daemon.
const SET_PASSWORD_SOURCE: &str = include_str!("set_password.html");

/// K2's own set-password page as served: in this build's brand's names.
pub fn set_password_html() -> &'static str {
    brand_pages::set_password()
}
/// Where K2's own set-password page lives on every front door.
pub const SET_PASSWORD_PATH: &str = "/cli/skin/password/set";
const APP_HTML: &str = include_str!("app.html");
const APP_CSS: &str = include_str!("app.css");
const APP_JS: &str = include_str!("app.js");

/// Cookie `Max-Age` and gateway map lifetime: the same TTL the daemon
/// gives the `k2skn_` session pass it mints on `/cli/skin/login`
/// (`skin::create_session_token` uses `connect_users::session_ttl_days`).
fn session_max_age_secs() -> i64 {
    k2_core::connect_users::session_ttl_days().saturating_mul(86_400)
}

#[derive(Clone)]
struct Session {
    token: String,
    /// Dropped from the map once past this; the pass is expired upstream
    /// by then too.
    expires: Instant,
}

struct Gateway {
    upstream_host: String,
    /// The published service id this helper serves (S24-8). Sent as `app`
    /// on every upstream login; never taken from the browser.
    app: String,
    root: Option<AppRoot>,
    sessions: Mutex<HashMap<String, Session>>,
    /// This App's framing headers (`Content-Security-Policy:
    /// frame-ancestors …` + `X-Frame-Options`), complete `\r\n` lines,
    /// written on every response (prd-app-frame-ancestors-v1 §4).
    frame_lines: String,
}

/// An App's folder as resolved once, when the helper starts (M2 review
/// G1): every file is then opened and checked against this, never a folder
/// resolved again per request (a folder swapped for a link after start
/// serves nothing). Only [`AppRoot::resolve`] makes one, so the folder is
/// always held as the kernel names it: a folder reached through a link
/// (macOS's `/var` -> `/private/var`, a workspace or home reached by a
/// link) compares equal to where its files really open, and the check
/// refuses only what is really outside.
#[derive(Debug, Clone)]
struct AppRoot(PathBuf);

impl AppRoot {
    fn resolve(dir: &Path) -> Result<AppRoot, String> {
        dunce::canonicalize(dir).map(AppRoot).map_err(|e| format!("the App's folder {}: {e}", dir.display()))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

#[derive(Debug)]
struct Args {
    listen: SocketAddr,
    app: String,
    upstream: String,
    root: Option<PathBuf>,
    frame: FramePolicy,
    /// `--home-id`: which daemon home started it (0.47.6; the start's
    /// check, `publish_runtime::gateways`). Not used while serving.
    home_id: Option<String>,
    /// `--exe-id DEV:INO`: the binary it was started from.
    exe_id: Option<String>,
}

/// What a running helper's argv says it is, read with the helper's own
/// grammar ([`parse_args`]), for the daemon's start and quit checks
/// (`publish_runtime::gateways`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperIdentity {
    pub listen_port: u16,
    pub upstream_port: u16,
    pub app: String,
    pub home_id: Option<String>,
    pub exe_id: Option<String>,
}

/// The flags [`parse_args`] reads; each may appear once in an identity.
const IDENTITY_FLAGS: &[&str] =
    &["--skin-gateway", "--listen", "--upstream", "--root", "--frame-ancestors", "--app", "--home-id", "--exe-id"];

/// `argv` (with its program at 0) as a helper's identity, or why it isn't
/// one. Stricter than the helper itself: the mode flag exactly once, no
/// flag twice (the helper would take the last), every value one the helper
/// accepts, and an upstream port that parses.
pub fn helper_identity(argv: &[String]) -> Result<HelperIdentity, String> {
    for flag in IDENTITY_FLAGS {
        let eq = format!("{flag}=");
        let n = argv.iter().skip(1).filter(|a| a.as_str() == *flag || a.starts_with(&eq)).count();
        if n > 1 || (*flag == "--skin-gateway" && n != 1) {
            return Err(format!("{flag} appears {n} times"));
        }
    }
    let a = parse_args(argv)?;
    let upstream_port = a
        .upstream
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .ok_or_else(|| format!("--upstream {} has no port", a.upstream))?;
    Ok(HelperIdentity { listen_port: a.listen.port(), upstream_port, app: a.app, home_id: a.home_id, exe_id: a.exe_id })
}

/// A stamp value: 1 to 64 of `[0-9a-f:]`.
fn stamp_ok(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && v.chars().all(|c| c.is_ascii_hexdigit() || c == ':')
}

/// Test-harness opt-in: when this env is `1` the helper exits as soon as
/// the process that spawned it is gone. Production never sets it — helpers
/// are `setsid` session leaders MEANT to survive a daemon restart
/// (`publish_runtime::boot_desired_running` reattaches by pid + port). On
/// Linux that needs the unit's stage-H drop-in (`KillMode=process`, root
/// helper `daemon handoff-dropin`); under the old `KillMode=control-group`
/// systemd killed the helper with the daemon (vs-live AR3). Set
/// by the integration harnesses so a killed / timed-out test binary can
/// not leave `k2-daemon --skin-gateway` orphans (2026-09-12: two survived
/// a `cargo test` run and were killed by hand).
pub const EXIT_WITH_PARENT_ENV: &str = "K2_PUBLISH_HELPER_EXIT_WITH_PARENT";

/// Poll `getppid()`; the daemon that spawned us dying reparents this
/// helper (to 1 / a subreaper), which is the exit signal. Unix only.
fn exit_with_parent_if_requested() {
    let requested = std::env::var(EXIT_WITH_PARENT_ENV)
        .map(|v| v.trim() == "1")
        .unwrap_or(false);
    if !requested {
        return;
    }
    #[cfg(unix)]
    {
        // SAFETY: getppid has no preconditions and cannot fail.
        let parent = unsafe { libc::getppid() };
        std::thread::Builder::new()
            .name("skin-gateway-parent-watch".into())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_millis(250));
                // SAFETY: as above.
                let now = unsafe { libc::getppid() };
                if now != parent {
                    eprintln!("skin-gateway: parent {parent} gone (now {now}); exiting");
                    std::process::exit(0);
                }
            })
            .expect("spawn parent-watch thread");
    }
}

/// Entry from `k2-daemon --skin-gateway …`. Does **not** boot the daemon.
pub fn run_from_args(args: &[String]) -> i32 {
    exit_with_parent_if_requested();
    match parse_args(args) {
        Ok(a) => {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("skin-gateway runtime: {e}");
                    return 1;
                }
            };
            match rt.block_on(serve(a)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("skin-gateway: {e}");
                    1
                }
            }
        }
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut listen: Option<SocketAddr> = None;
    let mut upstream: Option<String> = None;
    let mut root: Option<PathBuf> = None;
    let mut frame: Option<FramePolicy> = None;
    let mut app: Option<String> = None;
    let mut home_id: Option<String> = None;
    let mut exe_id: Option<String> = None;
    let mut i = 1usize;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--skin-gateway" {
            i += 1;
            continue;
        }
        let (key, inline) = if let Some(rest) = a.strip_prefix("--listen=") {
            ("--listen", Some(rest.to_string()))
        } else if let Some(rest) = a.strip_prefix("--upstream=") {
            ("--upstream", Some(rest.to_string()))
        } else if let Some(rest) = a.strip_prefix("--root=") {
            ("--root", Some(rest.to_string()))
        } else if let Some(rest) = a.strip_prefix("--frame-ancestors=") {
            ("--frame-ancestors", Some(rest.to_string()))
        } else if let Some(rest) = a.strip_prefix("--app=") {
            ("--app", Some(rest.to_string()))
        } else if let Some(rest) = a.strip_prefix("--home-id=") {
            ("--home-id", Some(rest.to_string()))
        } else if let Some(rest) = a.strip_prefix("--exe-id=") {
            ("--exe-id", Some(rest.to_string()))
        } else {
            (a, None)
        };
        match key {
            "--listen" => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or("--listen needs 127.0.0.1:PORT")?
                    }
                };
                let addr: SocketAddr = v
                    .parse()
                    .map_err(|_| format!("invalid --listen {v}"))?;
                if !addr.ip().is_loopback() {
                    return Err("--listen must be loopback 127.0.0.1".into());
                }
                listen = Some(addr);
            }
            "--upstream" => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i)
                            .cloned()
                            .ok_or("--upstream needs http://127.0.0.1:PORT")?
                    }
                };
                if !v.starts_with("http://127.0.0.1:") && !v.starts_with("http://localhost:") {
                    return Err("--upstream must be http://127.0.0.1:<daemon-port>".into());
                }
                upstream = Some(v.trim_end_matches('/').to_string());
            }
            "--root" => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or("--root needs a directory")?
                    }
                };
                root = Some(PathBuf::from(v));
            }
            "--frame-ancestors" => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i)
                            .cloned()
                            .ok_or("--frame-ancestors needs a source list")?
                    }
                };
                // The daemon builds this from the App's stored setting; the
                // helper re-validates and refuses to start on anything else.
                let p = FramePolicy::from_sources(&v)
                    .map_err(|e| format!("--frame-ancestors: {e}"))?;
                frame = Some(p);
            }
            "--app" => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or("--app needs the published service id")?
                    }
                };
                let v = v.trim().to_string();
                if v.is_empty()
                    || v == k2_core::skin::HOST_APP_ID
                    || !v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                {
                    return Err(format!("invalid --app {v:?} (a published service id)"));
                }
                app = Some(v);
            }
            "--home-id" | "--exe-id" => {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i).cloned().ok_or_else(|| format!("{key} needs a value"))?
                    }
                };
                if !stamp_ok(&v) {
                    return Err(format!("invalid {key} {v:?}"));
                }
                if key == "--home-id" {
                    home_id = Some(v);
                } else {
                    exe_id = Some(v);
                }
            }
            "--help" | "-h" => {
                return Err(
                    "k2-daemon --skin-gateway --listen 127.0.0.1:N --upstream http://127.0.0.1:DAEMON --app SERVICE_ID [--root DIR] [--frame-ancestors SOURCES]"
                        .into(),
                );
            }
            _ => return Err(format!("unknown skin-gateway flag {a}")),
        }
        i += 1;
    }
    let listen = listen.ok_or("missing --listen 127.0.0.1:N")?;
    let upstream = upstream.ok_or("missing --upstream http://127.0.0.1:DAEMON")?;
    // S24-8: required. The daemon always passes it (same binary, no skew);
    // a helper that doesn't know its App would sign guests in as `host`.
    let app = app.ok_or("missing --app SERVICE_ID (the published service this helper serves)")?;
    Ok(Args {
        listen,
        app,
        upstream,
        root,
        // No flag (a helper started by hand): the App default.
        frame: frame.unwrap_or_else(FramePolicy::app_default),
        home_id,
        exe_id,
    })
}

/// Synthesize helper argv (no exe). Daemon port is **current**, never persisted.
/// `--frame-ancestors` is always passed, so a helper's policy is explicit
/// in `ps` and the daemon's drift check can compare it.
/// `--app` names the published service (S24-8): every login this helper
/// makes is a login for that App only.
pub fn helper_argv(
    listen_port: u16,
    daemon_port: u16,
    root: Option<&Path>,
    frame: &FramePolicy,
    app: &str,
) -> Vec<String> {
    let mut v = vec![
        "--skin-gateway".into(),
        "--listen".into(),
        format!("127.0.0.1:{listen_port}"),
        "--upstream".into(),
        format!("http://127.0.0.1:{daemon_port}"),
        "--app".into(),
        app.to_string(),
    ];
    if let Some(root) = root {
        v.push("--root".into());
        v.push(root.display().to_string());
    }
    v.push("--frame-ancestors".into());
    v.push(frame.sources().to_string());
    v
}

pub fn never_proxy(path: &str) -> bool {
    let p = path_only(path);
    matches!(
        p,
        "/cli/sessions/grid"
            | "/cli/sessions/bytes"
            | "/cli/sessions/events"
            | "/cli/sessions/subscribe"
            | "/cli/grid"
            | "/cli/pty"
            | "/cli/auth/login"
            | "/events"
    ) || p.starts_with("/cli/terminal/")
        // 0.47.2 M1: a Connect login's second step and authenticator
        // set-up, like its password, never through an App's gateway.
        || p.starts_with("/cli/auth/mfa/")
        || p == "/cli/terminal"
        // Sew S28 §15.3: the pass mint and key routes are never reachable
        // from a browser through the gateway.
        || p.starts_with("/cli/sew/")
        // The server's LLM tokens are people-only (V26, 0.46.3): never
        // through the gateway, explicit rather than only default-deny. A
        // person's own wallet is `/cli/skin/wallet/*`.
        || p.starts_with("/cli/llm/")
        || p.starts_with("/v1/")
        || p == "/v1"
}

// The App-facing route table is one k2-core const shared with the App
// gateway link (runtime S14, §5.1, AR8); S23 generates it from
// `contract/catalog.json`.
pub use k2_core::app_surface::HTTP_ALLOWLIST;

/// POST routes the helper answers itself (login, logout, password). They
/// are not proxied as-is but they change state, so the cross-origin check
/// covers them (and the tests walk this list).
#[allow(dead_code)] // read by tests; the bin target compiles this module privately
pub const GATEWAY_POST_ROUTES: &[&str] = &[
    "/login",
    "/logout",
    "/cli/skin/password/reset",
    "/cli/skin/password/change",
];

/// Request-body ceiling for a route, when it has one. Only the chunked
/// upload: each request carries ONE chunk, so a body over a base64 chunk
/// plus slack can never be valid. Not a file-size limit (a file is any
/// number of chunks); other routes have none (each app decides).
pub fn request_body_cap(method: &str, path: &str) -> Option<usize> {
    if !method.eq_ignore_ascii_case("POST") {
        return None;
    }
    match path_only(path) {
        "/cli/fs/upload-chunk" => Some(k2_core::fs_guest_upload::MAX_UPLOAD_CHUNK_BODY),
        // app-user-profile §3.4: a picture (2 MiB in base64, plus slack);
        // the other profile and session writes are small.
        p if p == crate::app_profile_routes::PROFILE_IMAGE => Some(crate::app_profile_routes::MAX_BODY),
        p if crate::app_profile_routes::PASS_ROUTES.contains(&p) => Some(64 * 1024),
        // 0.46.9: a client log bundle (128 KiB) and an account deletion.
        p if p == crate::app_client_logs::SEND => Some(crate::app_client_logs::MAX_BODY),
        p if p == crate::app_account_deletion::DELETE => Some(crate::app_account_deletion::MAX_BODY),
        _ => None,
    }
}

fn body_cap_json(cap: usize, path: &str) -> String {
    if path_only(path) != "/cli/fs/upload-chunk" {
        return serde_json::json!({
            "ok": false,
            "error": { "code": "too_large", "hint": format!("this request carries at most {cap} bytes") },
        })
        .to_string();
    }
    serde_json::json!({
        "error": "too_large",
        "message": format!(
            "one upload-chunk request carries at most {cap} bytes of base64 ({} MiB decoded); send smaller chunks",
            k2_core::fs_commands::MAX_UPLOAD_CHUNK_SIZE / (1024 * 1024)
        ),
    })
    .to_string()
}

/// How long the helper waits for the daemon's answer. A final upload
/// chunk flushes the whole file to disk before it answers, which can
/// outlast the usual 10 s on a large file or a slow disk.
fn upstream_wait(path: &str) -> Duration {
    if path_only(path) == "/cli/fs/upload-chunk" {
        Duration::from_secs(300)
    } else {
        Duration::from_secs(10)
    }
}

pub fn allowlisted_http(method: &str, path: &str) -> bool {
    let p = path_only(path);
    let m = method.to_ascii_uppercase();
    HTTP_ALLOWLIST
        .iter()
        .any(|(am, ap)| *am == m.as_str() && *ap == p)
}

pub use k2_core::app_surface::WS_ALLOWLIST;

pub fn ws_required_param(path: &str) -> Option<&'static str> {
    let p = path_only(path);
    WS_ALLOWLIST
        .iter()
        .find(|(wp, _)| *wp == p)
        .map(|(_, param)| *param)
}

pub fn allowlisted_ws(path: &str) -> bool {
    ws_required_param(path).is_some()
}

/// GA2: true when some `&`-separated pair has exactly `key` and a non-empty
/// value. `xworkspace=a` and `workspace=` do not count. The daemon still
/// validates the value.
fn query_has_param(query: &str, key: &str) -> bool {
    query.split('&').any(|pair| match pair.split_once('=') {
        Some((k, v)) => k == key && !v.is_empty(),
        None => false,
    })
}

pub fn is_static_path(path: &str) -> bool {
    let p = path_only(path);
    p == "/" || p == "/login" || p == "/reset" || p == "/index.html" || p.starts_with("/assets") || p == SET_PASSWORD_PATH
}

fn path_only(path: &str) -> &str {
    path.split('?').next().unwrap_or(path)
}

async fn serve(args: Args) -> Result<(), String> {
    if let Some(root) = args.root.as_ref() {
        eprintln!(
            "skin-gateway: {} is PUBLIC (no cookie). Login guards Thread and files. Do not put wiki, contracts, or other private files in this folder.",
            root.display()
        );
    }
    // M2 review G1: the App's folder is resolved once, here; every file is
    // then opened and checked against this, never a root resolved again per
    // request (a folder swapped for a link after start serves nothing). A
    // folder that doesn't resolve fails the start, with the reason.
    let root = args.root.as_deref().map(AppRoot::resolve).transpose()?;
    let listener = TcpListener::bind(args.listen)
        .await
        .map_err(|e| format!("bind {}: {e}", args.listen))?;
    let host = args
        .upstream
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .to_string();
    let gw = Arc::new(Gateway {
        upstream_host: host,
        app: args.app,
        root,
        sessions: Mutex::new(HashMap::new()),
        frame_lines: args.frame.header_lines(),
    });
    serve_listener(listener, gw).await
}

async fn serve_listener(listener: TcpListener, gw: Arc<Gateway>) -> Result<(), String> {
    let mut backoff = k2_core::accept_backoff::AcceptBackoff::new("[skin-gateway]");
    loop {
        let stream = match listener.accept().await {
            Ok((stream, _)) => stream,
            Err(e) => match backoff.on_error(&e) {
                Some(pause) => {
                    tokio::time::sleep(pause).await;
                    continue;
                }
                None => return Err(format!("accept: {e}")),
            },
        };
        backoff.on_accept();
        let gw = Arc::clone(&gw);
        tokio::spawn(async move {
            let _ = handle_conn(gw, stream).await;
        });
    }
}

async fn handle_conn(gw: Arc<Gateway>, mut stream: TcpStream) -> Result<(), ()> {
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = match stream.read(&mut buf).await {
        Ok(0) | Err(_) => return Ok(()),
        Ok(n) => n,
    };
    // The head may arrive in more than one read (a long head split across
    // TCP segments or TLS records on the way here, feedback 39aecf94): read
    // on to its blank line, as the daemon's dispatcher does (GH #35/#37).
    // Never route on half a head: its cookie, Origin or Content-Length may
    // be in the half still to come. A head that doesn't end within the
    // buffer or 5 s is refused.
    let head_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while !buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
        let more = if n < buf.len() {
            tokio::time::timeout_at(head_deadline, stream.read(&mut buf[n..])).await
        } else {
            Ok(Ok(0))
        };
        match more {
            Ok(Ok(m)) if m > 0 => n += m,
            _ => {
                write_json(&gw, &mut stream, "400 Bad Request", r#"{"error":"incomplete request head"}"#).await;
                return Ok(());
            }
        }
    }
    let raw = &buf[..n];
    let header_end = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
    let (header_bytes, early_body) = match header_end {
        Some(end) => (&raw[..end], &raw[end..]),
        None => (raw, &raw[0..0]),
    };
    let head = String::from_utf8_lossy(header_bytes).into_owned();
    let mut body = early_body.to_vec();
    let first = head.lines().next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let path = path_only(&target).to_string();
    let content_length = head.lines().find_map(|l| {
        l.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    }).unwrap_or(0);
    // A route with a body ceiling (one upload chunk) refuses a bigger
    // Content-Length before reading or allocating anything for it.
    if let Some(cap) = request_body_cap(&method, &path) {
        if content_length > cap {
            write_json(&gw, &mut stream, "413 Payload Too Large", &body_cap_json(cap, &path)).await;
            let _ = stream.shutdown().await;
            let remaining = content_length.saturating_sub(body.len());
            crate::routes::http::drain_refused_body(&mut stream, Some(remaining)).await;
            return Ok(());
        }
    }
    // Grow with the bytes that actually arrive; never reserve the claimed
    // Content-Length up front (SEC-5: a huge claim was a huge allocation).
    while body.len() < content_length {
        let want = (content_length - body.len()).min(buf.len());
        match stream.read(&mut buf[..want]).await {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
        }
    }
    if body.len() > content_length {
        body.truncate(content_length);
    }
    let upgrade = header_has_upgrade(&head);
    let secure = request_is_secure(&head);
    // S24-14: a Secure request reads only `__Host-k2_skin_ui`; a plain
    // `k2_skin_ui` there is ignored.
    let cookie = extract_cookie(&head, cookie_name(secure));

    // CSRF / cross-site WebSocket hijack guard. Every state-changing
    // request (any method but GET/HEAD — including /login, /logout and
    // the password routes) and every WebSocket upgrade must come from this
    // app's own origin. Runs before any routing (the never-proxy list
    // included), the session lookup and any upstream connect, so a refused
    // request never reaches the daemon and a cross-origin one always gets
    // the one `cross_origin_refused` code, whatever path it named.
    // Rule and rationale: [`check_request_origin`].
    if needs_origin_check(&method, upgrade) {
        if let Err(_why) = check_request_origin(&head) {
            write_json(&gw, &mut stream, "403 Forbidden", CROSS_ORIGIN_REFUSED_JSON).await;
            return Ok(());
        }
    }

    // Never through the browser helper, from any origin. This includes
    // App-facing sockets that take only the App's own pass (Sew's
    // `/cli/sew/app/recordings/events`): the generated socket table lists
    // them for both doors, but a guest's session pass must never reach them.
    if never_proxy(&path) {
        write_json(&gw, &mut stream, "403 Forbidden", GATEWAY_FORBIDDEN_JSON).await;
        return Ok(());
    }

    if upgrade {
        if !allowlisted_ws(&path) {
            write_json(&gw, &mut stream, "403 Forbidden", GATEWAY_FORBIDDEN_JSON).await;
            return Ok(());
        }
        let Some(sid) = cookie else {
            write_json(&gw, &mut stream, "401 Unauthorized", r#"{"error":"not logged in"}"#).await;
            return Ok(());
        };
        let token = session_token(&gw, &sid).await;
        let Some(token) = token else {
            write_json(&gw, &mut stream, "401 Unauthorized", r#"{"error":"not logged in"}"#).await;
            return Ok(());
        };
        proxy_upgrade(&gw, &mut stream, &head, &target, &token).await;
        return Ok(());
    }

    match (method.as_str(), path.as_str()) {
        ("POST", "/login") => {
            handle_login(&gw, &mut stream, &head, &body, secure).await;
        }
        ("POST", "/logout") => {
            handle_logout(&gw, &mut stream, cookie.as_deref(), secure).await;
        }
        // Public consume; do not require cookie.
        ("POST", "/cli/skin/password/reset") => {
            handle_password_reset(&gw, &mut stream, &body).await;
        }
        ("POST", "/cli/skin/password/change") => {
            handle_password_change(&gw, &mut stream, cookie.as_deref(), &body, secure).await;
        }
        // Email Notifications' confirm and stop links (part 2, slice V):
        // public, no cookie; the link's token is the credential. The daemon
        // renders the page; the helper adds nothing but the page headers.
        (m, p) if (m == "GET" || m == "POST") && crate::email_notify::verify::is_public_page(p) => {
            handle_email_page(&gw, &mut stream, m, &target, &body).await;
        }
        (m, p) if (m == "GET" || m == "HEAD") && is_static_path(p) => {
            serve_static(&gw, &mut stream, p, m == "HEAD").await;
        }
        (m, p) if allowlisted_http(m, p) => {
            let Some(sid) = cookie else {
                write_json(&gw, &mut stream, "401 Unauthorized", r#"{"error":"not logged in"}"#).await;
                return Ok(());
            };
            let token = session_token(&gw, &sid).await;
            let Some(token) = token else {
                write_json(&gw, &mut stream, "401 Unauthorized", r#"{"error":"not logged in"}"#).await;
                return Ok(());
            };
            proxy_http(&gw, &mut stream, &method, &target, &head, &body, &token).await;
        }
        _ => {
            write_json(&gw, &mut stream, "404 Not Found", r#"{"error":"not found"}"#).await;
        }
    }
    Ok(())
}

fn header_has_upgrade(head: &str) -> bool {
    head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("upgrade:") && l.contains("websocket")
    })
}

/// GET and HEAD are reads (credentialed CORS reads fail, and `no-cors`
/// responses are opaque). Everything else, and every upgrade, is checked.
fn needs_origin_check(method: &str, upgrade: bool) -> bool {
    upgrade || !(method.eq_ignore_ascii_case("GET") || method.eq_ignore_ascii_case("HEAD"))
}

/// Why a request was refused. Only for tests and logs; the client always
/// gets [`CROSS_ORIGIN_REFUSED_JSON`].
#[derive(Debug, PartialEq, Eq)]
enum OriginRefusal {
    MultipleOrigin,
    MultipleSecFetchSite,
    SecFetchSiteForeign,
    NullOriginWithoutSecFetch,
    /// A browser's request (it sent `Sec-Fetch-Site`) with no `Origin`.
    MissingOrigin,
    BadHost,
    ForeignOrigin,
}

/// The CSRF rule for state-changing requests and WebSocket upgrades
/// (security-review-app-cookie-csrf-v1 §6 option 1).
///
/// 1. More than one `Origin` or `Sec-Fetch-Site` header: refused.
/// 2. `Sec-Fetch-Site`, when present, must be `same-origin` or `none`.
///    Browsers set it and page script cannot set it. A request with it
///    is a browser's, and a browser sends `Origin` on every request this
///    rule checks, so one with no `Origin` is refused (0.47.0, E5).
/// 3. `Origin`, when present, must be this app's own origin:
///    `<scheme>://<Host>` (see [`request_scheme`]), default port ignored,
///    case-insensitive. On a loopback Host both `http://` and `https://`
///    are accepted (dev, `--skin-gateway` on 127.0.0.1, roadmap skin).
///    Anything with a path, userinfo, or another host is refused. `Host`
///    cannot be set by a browser, so it names the origin the page is on.
/// 4. `Origin: null` is refused unless `Sec-Fetch-Site` passed rule 2.
///    A same-origin page with `Referrer-Policy: no-referrer` sends
///    `Origin: null` on POST, and `Sec-Fetch-Site: same-origin` vouches for
///    it; sandboxed frames, `data:` URLs and cross-site redirects (the
///    other sources of `null`) get `cross-site` and fail rule 2.
/// 5. **Neither header present:** allowed only without this helper's
///    session cookie (a server caller, `curl`, a `/login` POST). A request
///    that carries the cookie is cookie-authenticated, and one of those
///    with no `Origin` is refused (0.47.0, Kessel Steward ruling 2), with
///    or without fetch headers. A customer's own backend (BFF) that replays
///    the cookie server-side sends this App's own `Origin` with it. No SDK
///    replays it (the server SDK sends the person's pass to the daemon as
///    a bearer), so no window allowance is kept for it.
fn check_request_origin(head: &str) -> Result<(), OriginRefusal> {
    let origins = header_values(head, "origin");
    let sec_fetch = header_values(head, "sec-fetch-site");
    if origins.len() > 1 {
        return Err(OriginRefusal::MultipleOrigin);
    }
    if sec_fetch.len() > 1 {
        return Err(OriginRefusal::MultipleSecFetchSite);
    }
    if let Some(site) = sec_fetch.first() {
        let ok = site.eq_ignore_ascii_case("same-origin") || site.eq_ignore_ascii_case("none");
        if !ok {
            return Err(OriginRefusal::SecFetchSiteForeign);
        }
    }
    let Some(origin) = origins.first() else {
        // Rule 5: no browser signal at all and no session cookie (a server
        // caller) passes; a browser's request (rule 2) or one riding the
        // session cookie with no Origin doesn't.
        return if sec_fetch.is_empty() && !carries_session_cookie(head) { Ok(()) } else { Err(OriginRefusal::MissingOrigin) };
    };
    if origin.eq_ignore_ascii_case("null") {
        return if sec_fetch.is_empty() {
            Err(OriginRefusal::NullOriginWithoutSecFetch)
        } else {
            Ok(())
        };
    }
    let hosts = header_values(head, "host");
    if hosts.len() != 1 || hosts[0].is_empty() {
        return Err(OriginRefusal::BadHost);
    }
    if origin_matches_host(origin, hosts[0], request_scheme(head)) {
        Ok(())
    } else {
        Err(OriginRefusal::ForeignOrigin)
    }
}

/// Whether the request carries this helper's session cookie, under either
/// name: it is then cookie-authenticated, whatever scheme it came in on.
fn carries_session_cookie(head: &str) -> bool {
    [SECURE_COOKIE_NAME, COOKIE_NAME].iter().any(|n| extract_cookie(head, n).is_some())
}

/// True when `origin` is exactly `<scheme>://<host>` for this request.
fn origin_matches_host(origin: &str, host: &str, scheme: &str) -> bool {
    let Some((o_scheme, o_rest)) = origin.split_once("://") else {
        return false;
    };
    let o_scheme = o_scheme.to_ascii_lowercase();
    if o_scheme != "http" && o_scheme != "https" {
        return false;
    }
    if o_rest.is_empty()
        || o_rest
            .chars()
            .any(|c| matches!(c, '/' | '?' | '#' | '@' | ',' | '\\') || c.is_whitespace())
    {
        return false;
    }
    let scheme_ok = o_scheme == scheme || host_is_loopback(host);
    scheme_ok && normalize_authority(&o_scheme, o_rest) == normalize_authority(&o_scheme, host)
}

/// Lowercase `host[:port]` and drop the scheme's default port.
fn normalize_authority(scheme: &str, authority: &str) -> String {
    let a = authority.trim().to_ascii_lowercase();
    let default = if scheme == "https" { ":443" } else { ":80" };
    match a.strip_suffix(default) {
        Some(stripped) if !stripped.is_empty() => stripped.to_string(),
        _ => a,
    }
}

/// Host part of `host[:port]` / `[v6][:port]`.
fn host_name(host: &str) -> &str {
    let h = host.trim();
    if let Some(rest) = h.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match h.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => h,
    }
}

/// 127.0.0.0/8, ::1, `localhost`, `*.localhost`. Browsers treat these as
/// secure contexts over plain http; the helper itself only binds loopback.
fn host_is_loopback(host: &str) -> bool {
    let name = host_name(host).to_ascii_lowercase();
    if name == "localhost" || name.ends_with(".localhost") {
        return true;
    }
    name.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// The scheme the browser used to reach this app.
///
/// Behind the tunnel (`<label>.<sub>.k2.dev`, custom domains) TLS ends at
/// the daemon's tunnel TLS listener, which byte-splices to this helper and
/// adds **no** `X-Forwarded-Proto` (`tunnel_tls_listener.rs`,
/// `Route::Internal`). So the default for a non-loopback Host is `https`.
/// An explicit `X-Forwarded-Proto` (Caddy sets it on every proxied request)
/// wins: `http` from a plain-http front such as an air-gapped LAN door, or
/// `https` from a TLS front on loopback. A browser cannot add this header
/// to a cross-site request, so it only ever describes the sender's own
/// connection. Loopback Host with no header: `http` (dev).
fn request_scheme(head: &str) -> &'static str {
    if let Some(xfp) = header_value(head, "x-forwarded-proto") {
        let first = xfp.split(',').next().unwrap_or("").trim();
        if first.eq_ignore_ascii_case("https") {
            return "https";
        }
        if first.eq_ignore_ascii_case("http") {
            return "http";
        }
    }
    match header_value(head, "host") {
        Some(h) if host_is_loopback(h) => "http",
        _ => "https",
    }
}

/// `Secure` on the cookie: always, except a loopback/dev Host over http
/// or an explicit plain-http front ([`request_scheme`]).
fn request_is_secure(head: &str) -> bool {
    request_scheme(head) == "https"
}

/// Every value of header `name` (trimmed, empty values included), headers
/// only — the request line is skipped.
fn header_values<'a>(head: &'a str, name: &str) -> Vec<&'a str> {
    head.lines()
        .skip(1)
        .take_while(|l| !l.is_empty())
        .filter_map(|line| {
            let colon = line.find(':')?;
            line[..colon]
                .trim()
                .eq_ignore_ascii_case(name)
                .then(|| line[colon + 1..].trim())
        })
        .collect()
}

/// The `k2skn_` pass behind cookie `sid`, or `None` (unknown or expired;
/// an expired entry is dropped).
async fn session_token(gw: &Gateway, sid: &str) -> Option<String> {
    let mut g = gw.sessions.lock().await;
    match g.get(sid) {
        Some(s) if s.expires > Instant::now() => Some(s.token.clone()),
        Some(_) => {
            g.remove(sid);
            None
        }
        None => None,
    }
}

fn header_value<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    for line in head.lines() {
        let Some(colon) = line.find(':') else { continue };
        if line[..colon].eq_ignore_ascii_case(name) {
            let v = line[colon + 1..].trim();
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

fn extract_cookie(head: &str, name: &str) -> Option<String> {
    let raw = header_value(head, "cookie")?;
    for part in raw.split(';') {
        let part = part.trim();
        if let Some(v) = part.strip_prefix(name).and_then(|s| s.strip_prefix('=')) {
            let v = v.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// `HttpOnly; SameSite=Lax; Path=/; Max-Age=<pass TTL>`, plus `Secure`
/// unless the request is loopback/dev or an explicit plain-http front
/// ([`request_is_secure`]). Host-only (no `Domain`).
fn set_cookie_value(id: &str, secure: bool) -> String {
    let max_age = session_max_age_secs();
    let name = cookie_name(secure);
    let mut v = format!("{name}={id}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}");
    if secure {
        v.push_str("; Secure");
    }
    v
}

fn clear_cookie_value(secure: bool) -> String {
    let name = cookie_name(secure);
    let mut v = format!("{name}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0");
    if secure {
        v.push_str("; Secure");
    }
    v
}

async fn handle_login(
    gw: &Gateway,
    stream: &mut TcpStream,
    head: &str,
    body: &[u8],
    secure: bool,
) {
    let ct = header_value(head, "content-type").unwrap_or("");
    let (username, password) = parse_login_body(body, ct);
    if username.is_empty() || password.is_empty() {
        write_json(
            gw,
            stream,
            "401 Unauthorized",
            r#"{"error":"invalid username or password"}"#,
        )
        .await;
        return;
    }
    // S24-8: the App is this helper's own `--app`; the browser body is
    // parsed for username and password only, so a guest can't pick it.
    let payload = serde_json::json!({
        "username": username,
        "password": password,
        "app": gw.app,
    })
    .to_string();
    match upstream_json(
        gw,
        "POST",
        "/cli/skin/login",
        Some(payload.as_bytes()),
        None,
    )
    .await
    {
        Ok((status, resp_body)) => {
            if status != 200 {
                let body = if resp_body.contains("k2skn_") {
                    r#"{"error":"invalid username or password"}"#.to_string()
                } else {
                    resp_body
                };
                write_json(gw, stream, status_line(status), &body).await;
                return;
            }
            let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&resp_body) else {
                write_json(gw, stream, "502 Bad Gateway", r#"{"error":"login upstream"}"#).await;
                return;
            };
            let token = v
                .get("token")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            if !token.starts_with("k2skn_") {
                write_json(gw, stream, "502 Bad Gateway", r#"{"error":"login upstream"}"#).await;
                return;
            }
            if let Some(obj) = v.as_object_mut() {
                obj.remove("token");
            }
            let out = v.to_string();
            if out.contains("k2skn_") {
                write_json(gw, stream, "502 Bad Gateway", r#"{"error":"login upstream"}"#).await;
                return;
            }
            let sid = opaque_session_id();
            {
                let now = Instant::now();
                let mut g = gw.sessions.lock().await;
                // Drop passes that have expired so the map cannot grow forever.
                g.retain(|_, s| s.expires > now);
                g.insert(
                    sid.clone(),
                    Session {
                        token,
                        expires: now
                            + Duration::from_secs(session_max_age_secs().max(0) as u64),
                    },
                );
            }
            write_json_cookie(gw, stream, "200 OK", &out, &set_cookie_value(&sid, secure)).await;
        }
        Err(_) => {
            write_json(gw, stream, "502 Bad Gateway", r#"{"error":"login upstream"}"#).await;
        }
    }
}

fn parse_login_body(body: &[u8], content_type: &str) -> (String, String) {
    if content_type.to_ascii_lowercase().contains("application/json")
        || body.first().copied() == Some(b'{')
    {
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) {
            let username = v
                .get("username")
                .or_else(|| v.get("name"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let password = v
                .get("password")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            return (username, password);
        }
    }
    let s = String::from_utf8_lossy(body);
    let mut username = String::new();
    let mut password = String::new();
    for pair in s.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let k = k.trim();
            let v = urlencoding_lite(v);
            if k.eq_ignore_ascii_case("username") || k.eq_ignore_ascii_case("name") {
                username = v;
            } else if k.eq_ignore_ascii_case("password") {
                password = v;
            }
        }
    }
    (username, password)
}

fn urlencoding_lite(s: &str) -> String {
    let mut out = String::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(' '),
            b'%' if i + 2 < b.len() => {
                let hex = &s[i + 1..i + 3];
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v as char);
                    i += 3;
                    continue;
                }
                out.push('%');
            }
            c => out.push(c as char),
        }
        i += 1;
    }
    out
}

fn opaque_session_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

async fn handle_logout(gw: &Gateway, stream: &mut TcpStream, cookie: Option<&str>, secure: bool) {
    if let Some(sid) = cookie {
        let token = {
            let mut g = gw.sessions.lock().await;
            g.remove(sid).map(|s| s.token)
        };
        if let Some(token) = token {
            let _ = upstream_json(gw, "POST", "/cli/skin/logout", Some(b"{}"), Some(&token)).await;
        }
    }
    write_json_cookie(
        gw,
        stream,
        "200 OK",
        r#"{"ok":true}"#,
        &clear_cookie_value(secure),
    )
    .await;
}

/// `GET|POST /cli/email/verify|stop`: the daemon's page, sent on with the
/// page's own headers (strict CSP, no-store, DENY). Only `?t=` and the
/// form body go upstream; no cookie, no session.
async fn handle_email_page(gw: &Gateway, stream: &mut TcpStream, method: &str, target: &str, body: &[u8]) {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let query = strip_token_query(query);
    let up = if query.is_empty() { path.to_string() } else { format!("{path}?{query}") };
    let payload = (method == "POST" && !body.is_empty()).then_some(body);
    let page = match upstream_json(gw, method, &up, payload, None).await {
        Ok((status, html)) => crate::email_notify::verify::Page {
            status: match status {
                200 => "200 OK",
                404 => "404 Not Found",
                405 => "405 Method Not Allowed",
                _ => "500 Internal Server Error",
            },
            html,
        },
        Err(_) => crate::email_notify::verify::Page { status: "502 Bad Gateway", html: String::new() },
    };
    let _ = stream.write_all(crate::email_notify::verify::page_response(&page).as_bytes()).await;
    let _ = stream.flush().await;
}

async fn handle_password_reset(gw: &Gateway, stream: &mut TcpStream, body: &[u8]) {
    match upstream_json(
        gw,
        "POST",
        "/cli/skin/password/reset",
        Some(body),
        None,
    )
    .await
    {
        Ok((status, resp_body)) => {
            let body = if resp_body.contains("k2skn_") {
                r#"{"error":"invalid or expired reset token"}"#.to_string()
            } else {
                resp_body
            };
            write_json(gw, stream, status_line(status), &body).await;
        }
        Err(_) => {
            write_json(gw, stream, "502 Bad Gateway", r#"{"error":"reset upstream"}"#).await;
        }
    }
}

async fn handle_password_change(
    gw: &Gateway,
    stream: &mut TcpStream,
    cookie: Option<&str>,
    body: &[u8],
    secure: bool,
) {
    let Some(sid) = cookie else {
        write_json(gw, stream, "401 Unauthorized", r#"{"error":"not logged in"}"#).await;
        return;
    };
    let token = session_token(gw, sid).await;
    let Some(token) = token else {
        write_json(gw, stream, "401 Unauthorized", r#"{"error":"not logged in"}"#).await;
        return;
    };
    match upstream_json(
        gw,
        "POST",
        "/cli/skin/password/change",
        Some(body),
        Some(&token),
    )
    .await
    {
        Ok((status, resp_body)) => {
            let body = if resp_body.contains("k2skn_") {
                r#"{"error":"invalid password"}"#.to_string()
            } else {
                resp_body
            };
            // `{stay: true}` (app-user-profile §3.6.1, vs-live U3): the
            // daemon kept this pass, so the helper keeps its cookie too.
            let stayed = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .is_some_and(|v| v.get("stayed").and_then(serde_json::Value::as_bool) == Some(true));
            if status == 200 && stayed {
                write_json(gw, stream, "200 OK", &body).await;
            } else if status == 200 {
                gw.sessions.lock().await.remove(sid);
                write_json_cookie(gw, stream, "200 OK", &body, &clear_cookie_value(secure)).await;
            } else {
                write_json(gw, stream, status_line(status), &body).await;
            }
        }
        Err(_) => {
            write_json(gw, stream, "502 Bad Gateway", r#"{"error":"change upstream"}"#).await;
        }
    }
}

/// GET `/login`: `<dir>/login.html` when `--root` has it; else bundled.
/// Missing file is bundled, never 404 (130 regression).
fn login_static_bytes(root: Option<&AppRoot>) -> Vec<u8> {
    if let Some(root) = root {
        if let Ok((_, bytes)) = read_static_file(root, "/login") {
            return bytes;
        }
    }
    brand_pages::login().as_bytes().to_vec()
}

/// GET `/reset`: `<dir>/reset.html` when `--root` has it; else bundled.
/// Missing file is bundled, never 404.
fn reset_static_bytes(root: Option<&AppRoot>) -> Vec<u8> {
    if let Some(root) = root {
        if let Ok((_, bytes)) = read_static_file(root, "/reset") {
            return bytes;
        }
    }
    brand_pages::reset().as_bytes().to_vec()
}

async fn serve_static(gw: &Gateway, stream: &mut TcpStream, path: &str, head_only: bool) {
    if path == SET_PASSWORD_PATH {
        write_bytes(gw, stream, "200 OK", "text/html; charset=utf-8", set_password_html().as_bytes(), head_only).await;
        return;
    }
    if path == "/login" {
        let body = login_static_bytes(gw.root.as_ref());
        write_bytes(
            gw,
            stream,
            "200 OK",
            "text/html; charset=utf-8",
            &body,
            head_only,
        )
        .await;
        return;
    }
    if path == "/reset" {
        let body = reset_static_bytes(gw.root.as_ref());
        write_bytes(
            gw,
            stream,
            "200 OK",
            "text/html; charset=utf-8",
            &body,
            head_only,
        )
        .await;
        return;
    }
    if let Some(root) = gw.root.as_ref() {
        match read_static_file(root, path) {
            Ok((ct, bytes)) => {
                write_bytes(gw, stream, "200 OK", &ct, &bytes, head_only).await;
            }
            Err(_) => {
                write_json(gw, stream, "404 Not Found", r#"{"error":"not found"}"#).await;
            }
        }
        return;
    }
    let (ct, body): (&str, &[u8]) = match path {
        "/" | "/index.html" => ("text/html; charset=utf-8", brand_pages::app().as_bytes()),
        "/login" => ("text/html; charset=utf-8", brand_pages::login().as_bytes()),
        "/reset" => ("text/html; charset=utf-8", brand_pages::reset().as_bytes()),
        "/assets/app.css" => ("text/css; charset=utf-8", APP_CSS.as_bytes()),
        "/assets/app.js" => ("text/javascript; charset=utf-8", APP_JS.as_bytes()),
        _ => {
            write_json(gw, stream, "404 Not Found", r#"{"error":"not found"}"#).await;
            return;
        }
    };
    write_bytes(gw, stream, "200 OK", ct, body, head_only).await;
}

fn read_static_file(root: &AppRoot, url_path: &str) -> Result<(String, Vec<u8>), ()> {
    let rel = match url_path {
        "/" | "/index.html" => "index.html",
        "/login" => "login.html",
        "/reset" => "reset.html",
        p if p.starts_with('/') => &p[1..],
        p => p,
    };
    if rel.contains('\0') || rel.split('/').any(|c| c == "..") {
        return Err(());
    }
    // `root` is the folder as resolved at start (`Gateway::root`, an
    // `AppRoot`), never resolved again here; the file is resolved the same
    // way, so both sides are compared as the kernel names them.
    let joined = root.path().join(rel);
    let canon = dunce::canonicalize(&joined).map_err(|_| ())?;
    if !canon.starts_with(root.path()) {
        return Err(());
    }
    let bytes = read_inside(&canon, root)?;
    let ext = canon
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    // The MIME table is shared with K2's static file server (0.46.7 TC-2);
    // this helper's path list is its own (`is_static_path`, unchanged).
    Ok((crate::static_files::content_type(ext.as_deref()).to_string(), bytes))
}

/// Read `path` only if the file it opens is inside `root` (M2 review: the
/// check is on the opened handle, so a folder swapped for a link after the
/// name was checked is caught). Regular files only.
#[cfg(unix)]
fn read_inside(path: &Path, root: &AppRoot) -> Result<Vec<u8>, ()> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOCTTY).open(path).map_err(|_| ())?;
    if !f.metadata().map_err(|_| ())?.is_file() {
        return Err(());
    }
    let real = k2_core::agent_fence::fd_path(&f).ok_or(())?;
    if !real.starts_with(root.path()) {
        return Err(());
    }
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).map_err(|_| ())?;
    Ok(bytes)
}

#[cfg(not(unix))]
fn read_inside(path: &Path, _root: &AppRoot) -> Result<Vec<u8>, ()> {
    std::fs::read(path).map_err(|_| ())
}

fn upstream_addr(gw: &Gateway) -> Result<String, String> {
    Ok(gw.upstream_host.clone())
}

async fn connect_upstream(gw: &Gateway) -> Result<TcpStream, String> {
    let addr = upstream_addr(gw)?;
    tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(&addr))
        .await
        .map_err(|_| "upstream timeout".to_string())?
        .map_err(|e| format!("upstream connect: {e}"))
}

async fn upstream_json(
    gw: &Gateway,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    bearer: Option<&str>,
) -> Result<(u16, String), String> {
    let mut up = connect_upstream(gw).await?;
    let payload = body.unwrap_or(&[]);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        gw.upstream_host
    );
    if let Some(t) = bearer {
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    if !payload.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    } else if method == "POST" {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    up.write_all(req.as_bytes()).await.map_err(|e| e.to_string())?;
    if !payload.is_empty() {
        up.write_all(payload).await.map_err(|e| e.to_string())?;
    }
    up.flush().await.map_err(|e| e.to_string())?;
    let (_head, status, body) = read_http_message(&mut up, Duration::from_secs(10)).await?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

async fn read_http_message(
    stream: &mut TcpStream,
    wait: Duration,
) -> Result<(String, u16, Vec<u8>), String> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let header_end = loop {
        let n = tokio::time::timeout(wait, stream.read(&mut buf))
            .await
            .map_err(|_| "upstream header timeout".to_string())?
            .map_err(|e| e.to_string())?;
        if n == 0 {
            break None;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(i + 4);
        }
        if raw.len() > 64 * 1024 {
            return Err("upstream headers too large".into());
        }
    };
    let Some(end) = header_end else {
        return Err("upstream closed".into());
    };
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(502);
    let clen = head.lines().find_map(|l| {
        l.to_ascii_lowercase()
            .strip_prefix("content-length:")
            .and_then(|v| v.trim().parse::<usize>().ok())
    });
    let mut body = raw[end..].to_vec();
    if let Some(need) = clen {
        while body.len() < need {
            let n = tokio::time::timeout(wait, stream.read(&mut buf))
                .await
                .map_err(|_| "upstream body timeout".to_string())?
                .map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            body.extend_from_slice(&buf[..n]);
        }
        if body.len() > need {
            body.truncate(need);
        }
    }
    Ok((head, status, body))
}

/// Browser → gateway cookie; gateway → daemon Bearer. Never Cookie, never ?token=,
/// never forward browser Authorization.
async fn proxy_http(
    gw: &Gateway,
    client: &mut TcpStream,
    method: &str,
    target: &str,
    client_head: &str,
    body: &[u8],
    token: &str,
) {
    let path_q = if target.starts_with('/') {
        target
    } else {
        "/"
    };
    // Strip any incoming token= from the official origin.
    let (path, query) = match path_q.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_q, ""),
    };
    let query = strip_token_query(query);
    let target = if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{query}")
    };
    let mut up = match connect_upstream(gw).await {
        Ok(s) => s,
        Err(_) => {
            write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
            return;
        }
    };
    let mut req = format!(
        "{method} {target} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n",
        gw.upstream_host
    );
    if !body.is_empty() {
        let ct = header_value(client_head, "content-type").unwrap_or("application/json");
        req.push_str(&format!("Content-Type: {ct}\r\n"));
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    } else if method.eq_ignore_ascii_case("POST") {
        req.push_str("Content-Length: 0\r\n");
    }
    req.push_str("\r\n");
    if up.write_all(req.as_bytes()).await.is_err() {
        write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
        return;
    }
    if !body.is_empty() && up.write_all(body).await.is_err() {
        write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
        return;
    }
    let _ = up.flush().await;
    match read_http_message(&mut up, upstream_wait(&target)).await {
        Ok((head, _status, body)) => {
            // Rebuild so Content-Length matches the body we actually hold.
            let Some(first) = head.lines().next().filter(|l| l.starts_with("HTTP/")) else {
                write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
                return;
            };
            let mut out = format!("{first}\r\n");
            for line in head.lines().skip(1) {
                let l = line.to_ascii_lowercase();
                if l.starts_with("content-length:")
                    || l.starts_with("transfer-encoding:")
                    || l.starts_with("connection:")
                    || is_cors_header(line)
                    || is_frame_header(line)
                    || line.is_empty()
                {
                    continue;
                }
                out.push_str(line);
                out.push_str("\r\n");
            }
            // One framing policy per response: the daemon's own lines were
            // dropped above (two CSPs intersect and would cancel an opt-in).
            out.push_str(&gw.frame_lines);
            out.push_str(&format!("Content-Length: {}\r\nConnection: close\r\n\r\n", body.len()));
            let _ = client.write_all(out.as_bytes()).await;
            let _ = client.write_all(&body).await;
            let _ = client.flush().await;
        }
        Err(_) => {
            write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
        }
    }
}

/// `Access-Control-*` from the daemon (`ACAO: *`, `ACEH: *`) is never
/// passed to the browser: the helper serves one origin and needs no CORS.
fn is_cors_header(line: &str) -> bool {
    line.trim_start()
        .get(..15)
        .map(|p| p.eq_ignore_ascii_case("access-control-"))
        .unwrap_or(false)
}

/// `Content-Security-Policy` / `X-Frame-Options` from upstream. The helper
/// drops them and writes its own App policy instead.
fn is_frame_header(line: &str) -> bool {
    let name = line.split(':').next().unwrap_or("").trim();
    name.eq_ignore_ascii_case("content-security-policy")
        || name.eq_ignore_ascii_case("x-frame-options")
}

/// Rebuild an upstream upgrade response head without CORS headers. Framing
/// headers are replaced by this App's policy, except on the `101` itself
/// (a socket is not a document).
fn strip_cors_from_head(head: &str, frame_lines: &str) -> String {
    let mut out = String::with_capacity(head.len() + frame_lines.len());
    let switching = head
        .split("\r\n")
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        == Some("101");
    for line in head.split("\r\n") {
        if line.is_empty() {
            continue;
        }
        if is_cors_header(line) || is_frame_header(line) {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    if !switching {
        out.push_str(frame_lines);
    }
    out.push_str("\r\n");
    out
}

fn strip_token_query(query: &str) -> String {
    let mut out = String::new();
    for pair in query.split('&') {
        if pair.is_empty() || pair.starts_with("token=") {
            continue;
        }
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(pair);
    }
    out
}

async fn proxy_upgrade(
    gw: &Gateway,
    client: &mut TcpStream,
    client_head: &str,
    target: &str,
    token: &str,
) {
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target, ""),
    };
    let query = strip_token_query(query);
    let Some(param) = ws_required_param(path) else {
        write_json(gw, client, "403 Forbidden", GATEWAY_FORBIDDEN_JSON).await;
        return;
    };
    if !query_has_param(&query, param) {
        let body = format!(r#"{{"error":"missing {param} query parameter"}}"#);
        write_json(gw, client, "400 Bad Request", &body).await;
        return;
    }
    let target = if query.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{query}")
    };
    let mut up = match connect_upstream(gw).await {
        Ok(s) => s,
        Err(_) => {
            write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
            return;
        }
    };
    let mut req = format!(
        "GET {target} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n",
        gw.upstream_host
    );
    for name in [
        "sec-websocket-key",
        "sec-websocket-version",
        "sec-websocket-protocol",
        "sec-websocket-extensions",
        "origin",
    ] {
        if let Some(v) = header_value(client_head, name) {
            req.push_str(&format!("{name}: {v}\r\n"));
        }
    }
    req.push_str("\r\n");
    if up.write_all(req.as_bytes()).await.is_err() {
        write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
        return;
    }
    let _ = up.flush().await;
    // Read the daemon's handshake reply head, drop CORS headers, then
    // splice. Bytes after the head (a refusal body, or the first frames)
    // are passed through untouched.
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break Some(i + 4);
        }
        if raw.len() > 64 * 1024 {
            break None;
        }
        match tokio::time::timeout(Duration::from_secs(10), up.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => raw.extend_from_slice(&chunk[..n]),
            _ => break None,
        }
    };
    let Some(end) = head_end else {
        if raw.is_empty() {
            write_json(gw, client, "502 Bad Gateway", r#"{"error":"upstream"}"#).await;
        } else {
            // Unparseable head: forward as-is rather than guess.
            let _ = client.write_all(&raw).await;
        }
        return;
    };
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let out = strip_cors_from_head(&head, &gw.frame_lines);
    if client.write_all(out.as_bytes()).await.is_err() {
        return;
    }
    if end < raw.len() && client.write_all(&raw[end..]).await.is_err() {
        return;
    }
    let _ = client.flush().await;
    let _ = tokio::io::copy_bidirectional(client, &mut up).await;
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        400 => "400 Bad Request",
        // A locked login passes through to the browser as-is (a client BFF ask).
        423 => "423 Locked",
        429 => "429 Too Many Requests",
        502 => "502 Bad Gateway",
        _ => "500 Internal Server Error",
    }
}

async fn write_json(gw: &Gateway, stream: &mut TcpStream, status: &str, body: &str) {
    write_bytes(gw, stream, status, "application/json", body.as_bytes(), false).await;
}

async fn write_json_cookie(
    gw: &Gateway,
    stream: &mut TcpStream,
    status: &str,
    body: &str,
    cookie: &str,
) {
    let frame_lines = &gw.frame_lines;
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n{frame_lines}Set-Cookie: {cookie}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.flush().await;
}

/// Response head for every helper-made reply. `frame_lines` is the App's
/// framing policy ([`Gateway::frame_lines`]), on 200s and errors alike.
fn http_headers(status: &str, ct: &str, len: usize, frame_lines: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {len}\r\nCache-Control: no-store\r\n{frame_lines}Connection: close\r\n\r\n"
    )
}

async fn write_bytes(
    gw: &Gateway,
    stream: &mut TcpStream,
    status: &str,
    ct: &str,
    body: &[u8],
    head_only: bool,
) {
    let resp = http_headers(status, ct, body.len(), &gw.frame_lines);
    let _ = stream.write_all(resp.as_bytes()).await;
    if !head_only {
        let _ = stream.write_all(body).await;
    }
    let _ = stream.flush().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sew report: a static App's `.wasm`, `.mjs` and web fonts were served
    /// as `application/octet-stream`, which browsers refuse for
    /// `WebAssembly.instantiateStreaming` and module scripts.
    /// M2 review: links inside an App's folder never serve a file outside
    /// it: a link to a file outside, a link to a folder outside, and the
    /// handle check itself (a name checked, then swapped for a link out,
    /// is refused at the read).
    #[cfg(unix)]
    #[test]
    fn links_inside_an_app_folder_serve_nothing_outside_it() {
        let base = std::env::temp_dir().join(format!("k2-gw-links-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        let root = base.join("site");
        let secret_dir = base.join("secret");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(&secret_dir).unwrap();
        std::fs::write(secret_dir.join("daemon.token"), "TOKEN").unwrap();
        std::fs::write(root.join("index.html"), "<p>hi</p>").unwrap();
        std::os::unix::fs::symlink(secret_dir.join("daemon.token"), root.join("token.txt")).unwrap();
        std::os::unix::fs::symlink(&secret_dir, root.join("assets/out")).unwrap();
        let root_c = AppRoot::resolve(&root).unwrap();
        assert!(read_static_file(&root_c, "/index.html").is_ok(), "its own page");
        assert!(read_static_file(&root_c, "/token.txt").is_err(), "a link to a file outside");
        assert!(read_static_file(&root_c, "/assets/out/daemon.token").is_err(), "a link to a folder outside");
        // The handle check: the name inside, the opened file outside.
        assert!(read_inside(&root.join("token.txt"), &root_c).is_err(), "checked where it opened");
        assert_eq!(read_inside(&root_c.path().join("index.html"), &root_c).unwrap(), b"<p>hi</p>");
        // Review G1: the folder swapped for a link out after start (the
        // gateway holds the folder as resolved then): nothing is served.
        std::fs::remove_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(&secret_dir, &root).unwrap();
        assert!(read_static_file(&root_c, "/daemon.token").is_err(), "the swapped folder serves nothing");
        let _ = std::fs::remove_file(&root);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 0.46.18 soak (macOS nightly): an App's folder reached through a
    /// linked parent (macOS's `/var` -> `/private/var`; a workspace or home
    /// reached by a link on any OS) serves its own pages, sign-in and reset
    /// pages, from the file helpers and over the helper itself, and still
    /// serves nothing a link inside it points out to. The folder is given
    /// as the link spells it, the way `--root` may arrive.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_app_folder_reached_through_a_linked_parent_serves_its_pages() {
        let base = std::env::temp_dir().join(format!("k2-gw-via-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        let real = base.join("real");
        let site = real.join("site");
        std::fs::create_dir_all(site.join("assets")).unwrap();
        std::fs::write(site.join("index.html"), "<p>via home</p>").unwrap();
        std::fs::write(site.join("login.html"), "<title>Via Login</title>").unwrap();
        std::fs::write(site.join("reset.html"), "<title>Via Reset</title>").unwrap();
        std::fs::write(site.join("assets/a.css"), "b{}").unwrap();
        // Beside the folder, under the same linked parent: outside it all the same.
        std::fs::write(real.join("secret.txt"), "TOKEN").unwrap();
        std::os::unix::fs::symlink(real.join("secret.txt"), site.join("secret.txt")).unwrap();
        std::os::unix::fs::symlink(&real, base.join("via")).unwrap();
        let given = base.join("via/site");

        let root = AppRoot::resolve(&given).expect("the App's folder");
        assert_ne!(root.path(), given.as_path(), "the folder as given runs through a link");
        assert_eq!(read_static_file(&root, "/").expect("its index").1, b"<p>via home</p>");
        assert_eq!(read_static_file(&root, "/assets/a.css").expect("its asset").1, b"b{}");
        assert_eq!(login_static_bytes(Some(&root)), b"<title>Via Login</title>", "its own sign-in page");
        assert_eq!(reset_static_bytes(Some(&root)), b"<title>Via Reset</title>", "its own reset page");
        assert!(read_static_file(&root, "/secret.txt").is_err(), "a link out of the folder");
        assert!(read_inside(&given.join("secret.txt"), &root).is_err(), "checked where it opened");

        // Over the helper, started with the folder as the link spells it.
        let helper = start_helper_with(k2_core::test_env::loopback_test_port(), Some(given.clone()), &FramePolicy::app_default()).await;
        let host = format!("Host: {APP}\r\n");
        for (path, want) in [("/", "via home"), ("/login", "Via Login"), ("/reset", "Via Reset"), ("/assets/a.css", "b{}")] {
            let r = send(helper, "GET", path, &host, "").await;
            assert_eq!(r.status, 200, "GET {path}: {}", r.head);
            assert!(r.body.contains(want), "GET {path}: {}", r.body);
        }
        let r = send(helper, "GET", "/secret.txt", &host, "").await;
        assert_eq!(r.status, 404, "a link out of the folder: {}", r.body);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn read_static_file_types_web_assets() {
        let root = std::env::temp_dir().join(format!(
            "k2-gw-mime-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(root.join("assets")).expect("assets dir");
        // The gateway holds its folder resolved (`Gateway::root`).
        let root = AppRoot::resolve(&root).unwrap();
        let cases = [
            ("index.html", "text/html; charset=utf-8"),
            ("assets/a.css", "text/css; charset=utf-8"),
            ("assets/a.js", "text/javascript; charset=utf-8"),
            ("assets/a.mjs", "text/javascript; charset=utf-8"),
            ("assets/a.wasm", "application/wasm"),
            ("assets/a.woff2", "font/woff2"),
            ("assets/a.woff", "font/woff"),
            ("assets/a.ttf", "font/ttf"),
            ("assets/a.otf", "font/otf"),
            ("assets/a.svg", "image/svg+xml"),
            ("assets/a.png", "image/png"),
            ("assets/a.jpg", "image/jpeg"),
            ("assets/a.jpeg", "image/jpeg"),
            ("assets/a.gif", "image/gif"),
            ("assets/a.webp", "image/webp"),
            ("assets/a.avif", "image/avif"),
            ("assets/a.ico", "image/x-icon"),
            ("assets/a.json", "application/json"),
            ("assets/a.js.map", "application/json"),
            ("manifest.webmanifest", "application/manifest+json"),
            ("assets/a.txt", "text/plain; charset=utf-8"),
            ("assets/A.WASM", "application/wasm"),
            ("assets/blob.bin", "application/octet-stream"),
        ];
        for (rel, _) in cases {
            std::fs::write(root.path().join(rel), b"x").expect("write asset");
        }
        for (rel, want) in cases {
            let (ct, bytes) = read_static_file(&root, &format!("/{rel}"))
                .unwrap_or_else(|_| panic!("read /{rel}"));
            assert_eq!(ct, want, "content type for {rel}");
            assert_eq!(bytes, b"x");
        }
        std::fs::remove_dir_all(root.path()).expect("cleanup");
    }

    /// vs-live TA-3 (0.46.7): moving the MIME table into `static_files`
    /// doesn't change what the `--skin` helper serves; `k2 publish` keeps
    /// its own model. This pins its path list.
    #[test]
    fn the_helper_static_path_list_is_pinned() {
        for p in ["/", "/index.html", "/login", "/reset", "/assets/app.js", "/assets", "/login?next=/", SET_PASSWORD_PATH] {
            assert!(is_static_path(p), "{p} is the helper's");
        }
        for p in ["/favicon.ico", "/sw.js", "/manifest.webmanifest", "/robots.txt", "/app.wasm", "/docs/", "/index.htm"] {
            assert!(!is_static_path(p), "{p} is not the helper's (static Apps serve it, not --skin)");
        }
    }

    #[test]
    fn never_proxy_covers_prd_g8() {
        for p in [
            "/cli/sessions/grid",
            "/cli/sessions/bytes",
            "/cli/sessions/events",
            "/cli/sessions/subscribe",
            "/cli/grid",
            "/cli/pty",
            "/cli/terminal/foo",
            "/cli/auth/login",
            "/cli/auth/mfa/verify",
            "/cli/auth/mfa/begin",
            "/v1/w",
            "/events",
        ] {
            assert!(never_proxy(p), "{p}");
        }
        assert!(!never_proxy("/cli/thread"));
        assert!(!never_proxy("/cli/thread/post"));
        assert!(!never_proxy("/cli/overlay/events"));
        assert!(!never_proxy("/cli/skin/agents"));
        assert!(!never_proxy("/cli/skin/password/reset"));
        assert!(!never_proxy("/cli/skin/password/change"));
        assert!(!never_proxy("/cli/skin/password/forgot"));
        // V26 (0.46.3): the server's LLM tokens never; a person's own
        // wallet verbs are allow-listed helper rows.
        for p in ["/cli/llm/accounts/list", "/cli/llm/accounts/login/status", "/cli/llm/accounts/switch"] {
            assert!(never_proxy(p), "{p}");
            assert!(!allowlisted_http("GET", p) && !allowlisted_http("POST", p), "{p}");
        }
        assert!(!never_proxy("/cli/skin/wallet/list"));
        assert!(allowlisted_http("GET", "/cli/skin/wallet/list"));
        assert!(allowlisted_http("POST", "/cli/skin/wallet/add"));
        assert!(!allowlisted_http("GET", "/cli/skin/wallet/add"));
    }

    #[test]
    fn allowlist_is_exact_not_thread_star() {
        assert!(allowlisted_http("GET", "/cli/thread"));
        assert!(allowlisted_http("POST", "/cli/thread/post"));
        assert!(allowlisted_http("POST", "/cli/thread/answer"));
        assert!(allowlisted_http("POST", "/cli/thread/void"));
        assert!(!allowlisted_http("GET", "/cli/thread/post"));
        assert!(!allowlisted_http("GET", "/cli/thread/foo"));
        assert!(!allowlisted_http("GET", "/cli/thread/answer"));
        assert!(!allowlisted_http("POST", "/cli/thread"));
        assert!(!allowlisted_http("POST", "/cli/thread/ask"));
        assert!(!allowlisted_http("POST", "/cli/thread/secret"));
        assert!(allowlisted_ws("/cli/overlay/events?conversation=abc"));
        assert!(allowlisted_ws("/cli/fs/events?workspace=docs"));
        assert!(allowlisted_http("GET", "/cli/fs/read-dir"));
        assert!(allowlisted_http("HEAD", "/cli/fs/read-dir"));
        assert!(allowlisted_http("GET", "/cli/fs/read-file"));
        assert!(allowlisted_http("HEAD", "/cli/fs/read-file"));
        assert!(allowlisted_http("POST", "/cli/fs/write-file"));
        assert!(allowlisted_http("GET", "/cli/fs/read-binary"));
        assert!(allowlisted_http("HEAD", "/cli/fs/read-binary"));
        assert!(allowlisted_http("GET", "/cli/fs/read-range"));
        assert!(allowlisted_http("HEAD", "/cli/fs/read-range"));
        assert!(allowlisted_http("POST", "/cli/fs/upload-binary"));
        assert!(allowlisted_http("POST", "/cli/fs/create"));
        assert!(allowlisted_http("POST", "/cli/fs/copy"));
        assert!(allowlisted_http("POST", "/cli/fs/move"));
        assert!(allowlisted_http("POST", "/cli/workspace/ensure-pinned-chat"));
        assert!(!allowlisted_ws("/cli/sessions/events"));
        assert!(!allowlisted_http("GET", "/cli/fs/info"));
        assert!(!allowlisted_http("POST", "/cli/fs/delete"));
        // Guest resumable upload (POST only; GET stays out).
        assert!(allowlisted_http("POST", "/cli/fs/upload-chunk"));
        assert!(!allowlisted_http("GET", "/cli/fs/upload-chunk"));
        assert!(!allowlisted_http("GET", "/cli/fs/events"));
        assert!(!allowlisted_http("POST", "/cli/fs/read-dir"));
        assert!(!allowlisted_http("GET", "/cli/fs/search-tree"));
        assert!(!never_proxy("/cli/fs/events"));
        assert!(!never_proxy("/cli/fs/read-dir"));
        assert!(!never_proxy("/cli/fs/read-binary"));
        assert!(!never_proxy("/cli/workspace/ensure-pinned-chat"));
        assert!(allowlisted_http("GET", "/cli/feedback/list"));
        assert!(allowlisted_http("HEAD", "/cli/feedback/list"));
        assert!(allowlisted_http("GET", "/cli/feedback/show"));
        assert!(allowlisted_http("HEAD", "/cli/feedback/show"));
        assert!(allowlisted_http("POST", "/cli/feedback/create"));
        assert!(allowlisted_http("POST", "/cli/feedback/comment"));
        assert!(allowlisted_http("POST", "/cli/feedback/answer"));
        assert!(allowlisted_http("POST", "/cli/feedback/resolve"));
        assert!(!allowlisted_http("GET", "/cli/feedback/waiting-count"));
        assert!(!allowlisted_http("GET", "/cli/feedback/list-all"));
        // prd-app-tickets-websocket-v1: assign is an app door (tickets:post).
        assert!(allowlisted_http("POST", "/cli/feedback/assign"));
        assert!(!allowlisted_http("GET", "/cli/feedback/assign"));
        assert!(!allowlisted_http("GET", "/cli/feedback/foo"));
        assert!(!allowlisted_http("POST", "/cli/feedback/foo"));
        assert!(!allowlisted_http("GET", "/cli/tickets"));
        assert!(!allowlisted_ws("/cli/feedback/list"));
        assert!(!allowlisted_ws("/cli/sessions/events"));
        assert!(allowlisted_http("GET", "/cli/wiki/index"));
        assert!(allowlisted_http("HEAD", "/cli/wiki/index"));
        assert!(allowlisted_http("GET", "/cli/wiki/note"));
        assert!(allowlisted_http("HEAD", "/cli/wiki/note"));
        assert!(!allowlisted_http("GET", "/cli/wiki/seed"));
        assert!(!allowlisted_http("POST", "/cli/wiki/seed"));
        assert!(!allowlisted_http("GET", "/cli/wiki/serve"));
        assert!(!allowlisted_http("POST", "/cli/wiki/serve"));
        assert!(!allowlisted_http("GET", "/cli/wiki/chat"));
        assert!(!allowlisted_http("POST", "/cli/wiki/chat"));
        assert!(!allowlisted_http("GET", "/cli/wiki/serve/status"));
        assert!(!allowlisted_http("GET", "/cli/wiki/status"));
        assert!(!allowlisted_http("GET", "/cli/wiki/foo"));
        assert!(!allowlisted_http("GET", "/cli/wiki/read"));
        assert!(!allowlisted_http("GET", "/cli/notes"));
        assert!(!allowlisted_http("POST", "/cli/wiki/index"));
        assert!(!allowlisted_ws("/cli/wiki/index"));
        assert!(!allowlisted_ws("/cli/wiki/note"));
        assert!(allowlisted_http("GET", "/cli/store/list"));
        assert!(allowlisted_http("HEAD", "/cli/store/list"));
        assert!(allowlisted_http("GET", "/cli/store/get"));
        assert!(allowlisted_http("HEAD", "/cli/store/get"));
        assert!(allowlisted_http("GET", "/cli/store/query"));
        assert!(allowlisted_http("HEAD", "/cli/store/query"));
        assert!(!allowlisted_http("POST", "/cli/store/put"));
        assert!(!allowlisted_http("POST", "/cli/store/create"));
        assert!(!allowlisted_http("POST", "/cli/store/rm"));
        assert!(!allowlisted_http("POST", "/cli/store/drop"));
        assert!(!allowlisted_http("GET", "/cli/store/put"));
        assert!(!allowlisted_http("GET", "/cli/store/foo"));
        assert!(!allowlisted_http("GET", "/cli/db/dsn"));
        assert!(!allowlisted_http("GET", "/cli/db/list"));
        assert!(!allowlisted_http("GET", "/cli/db/status"));
        assert!(!allowlisted_http("POST", "/cli/db/create"));
        assert!(allowlisted_http("GET", "/cli/db/tables"));
        assert!(allowlisted_http("HEAD", "/cli/db/tables"));
        assert!(allowlisted_http("GET", "/cli/db/rows"));
        assert!(allowlisted_http("HEAD", "/cli/db/rows"));
        assert!(allowlisted_http("POST", "/cli/db/rows"));
        assert!(allowlisted_http("POST", "/cli/db/rows/update"));
        assert!(allowlisted_http("POST", "/cli/db/rows/delete"));
        assert!(allowlisted_http("POST", "/cli/db/query"));
        assert!(!allowlisted_http("GET", "/cli/db/query"));
        assert!(!allowlisted_http("HEAD", "/cli/db/query"));
        assert!(!allowlisted_http("POST", "/cli/db/query/foo"));
        assert!(!allowlisted_ws("/cli/db/query"));
        assert!(!allowlisted_http("POST", "/cli/db/rows/foo"));
        assert!(!allowlisted_http("GET", "/cli/db/foo"));
        assert!(!allowlisted_http("GET", "/cli/db/dump"));
        assert!(!allowlisted_http("GET", "/cli/db/migrate"));
        assert!(!allowlisted_ws("/cli/db/tables"));
        assert!(!allowlisted_ws("/cli/db/rows"));
        assert!(!allowlisted_ws("/cli/store/list"));
        assert!(!allowlisted_ws("/cli/store/get"));
        assert!(!allowlisted_ws("/cli/store/query"));
        assert!(
            allowlisted_http("POST", "/cli/skin/password/change"),
            "change is cookie→Bearer"
        );
        assert!(
            !allowlisted_http("POST", "/cli/skin/password/reset"),
            "reset is public, not cookie-gated"
        );
        assert!(
            !allowlisted_http("POST", "/cli/skin/password/forgot"),
            "forgot 404s on --skin"
        );
        assert!(!allowlisted_http("GET", "/cli/skin/password/change"));
        assert!(!allowlisted_http("POST", "/cli/skin/users/password"));
        assert!(!allowlisted_http("POST", "/cli/skin/users/unlock"));
        assert!(!allowlisted_http("POST", "/cli/users/unlock"));
        assert!(
            !allowlisted_http("POST", "/cli/skin/users/email"),
            "users/email is roster mutate, not --skin"
        );
        assert!(
            !allowlisted_http("POST", "/cli/skin/users/full-name"),
            "users/full-name is owner roster mutate, not --skin"
        );
        assert!(
            !allowlisted_http("POST", "/cli/skin/users/agent"),
            "the agent mark is owner-only, never through the app gateway"
        );
        assert!(
            !allowlisted_http("GET", "/cli/skin/grants"),
            "grants are owner-only, not --skin"
        );
        assert!(!allowlisted_http("POST", "/cli/skin/grants"));
        assert!(!allowlisted_http("POST", "/cli/skin/grants/delete"));
        assert!(!allowlisted_http("POST", "/cli/skin/grants/enabled"));
        assert!(!allowlisted_http("POST", "/cli/skin/grants/host"));
        assert!(!allowlisted_http("GET", "/cli/skin/templates"));
        assert!(!allowlisted_http("POST", "/cli/skin/templates"));
        assert!(!allowlisted_http("POST", "/cli/skin/templates/apply"));
        assert!(!allowlisted_http("POST", "/cli/skin/templates/lines"));
    }

    #[test]
    fn app_resource_activity_rename_allowlist_is_exact() {
        assert!(allowlisted_http("GET", "/cli/workspace/resources"));
        assert!(allowlisted_http(
            "GET",
            "/cli/workspace/resources?workspace=sales"
        ));
        assert!(allowlisted_http("POST", "/cli/workspace/resources/add"));
        assert!(allowlisted_http("POST", "/cli/workspace/resources/remove"));
        assert!(!allowlisted_http("POST", "/cli/workspace/resources"));
        assert!(!allowlisted_http("GET", "/cli/workspace/resources/add"));
        assert!(!allowlisted_http("GET", "/cli/workspace/resources/remove"));
        assert!(!allowlisted_http(
            "POST",
            "/cli/workspace/resources/add/foo"
        ));
        assert!(!allowlisted_http("GET", "/cli/workspace/resources/foo"));

        assert!(allowlisted_http("POST", "/cli/fs/rename"));
        assert!(!allowlisted_http("GET", "/cli/fs/rename"));
        assert!(!allowlisted_http("POST", "/cli/fs/rename/foo"));

        // AP3: the guest snapshot is one exact GET. (The chat transcript
        // route was deleted in 0.46.5; it is not on any list.)
        assert!(allowlisted_http("GET", "/cli/activity/snapshot"));
        assert!(allowlisted_http("GET", "/cli/activity/snapshot?workspace=sales"));
        assert!(!allowlisted_http("POST", "/cli/activity/snapshot"));
        assert!(!allowlisted_http("HEAD", "/cli/activity/snapshot"));
        assert!(!allowlisted_http("GET", "/cli/activity/snapshot/foo"));
        // 0.46.3: the counts-only ear's catch-up (`thread.activity`) is an
        // App door; the handler answers a guest the guest projection only.
        assert!(allowlisted_http("GET", "/cli/thread/activity"));
        assert!(allowlisted_http("GET", "/cli/thread/activity?addr=sales"));
        assert!(!allowlisted_http("POST", "/cli/thread/activity"));
        assert!(!allowlisted_ws("/cli/thread/activity"));
        assert!(!allowlisted_http("GET", "/cli/chat/transcript"));

        // 0.45.5 app identity surface: identity GET/HEAD/POST, handle POST
        // only; none of the owner identity routes, and no prefix match.
        assert!(allowlisted_http("GET", "/cli/agent/identity?workspace=sales"));
        assert!(allowlisted_http("HEAD", "/cli/agent/identity"));
        assert!(allowlisted_http("POST", "/cli/agent/identity"));
        assert!(allowlisted_http("POST", "/cli/agent/handle"));
        assert!(!allowlisted_http("GET", "/cli/agent/handle"));
        assert!(!allowlisted_http("POST", "/cli/agent/identity/x"));
        assert!(!allowlisted_http("GET", "/cli/agent/conf"));
        assert!(!allowlisted_http("POST", "/cli/agent/update"));
        assert!(!allowlisted_http("POST", "/cli/workspace/set-handle"));
        assert!(!allowlisted_http("POST", "/cli/workspace/set-agent-display-name"));
        assert!(!allowlisted_http("POST", "/cli/projects/update"));
        assert!(!allowlisted_http("POST", "/cli/projects/set-icon"));

        assert!(allowlisted_ws("/cli/activity/events"));
        assert!(allowlisted_ws("/cli/activity/events?workspace=sales"));
        assert!(!allowlisted_ws("/cli/activity/events/foo"));
        assert!(!allowlisted_ws("/cli/activity/events/foo?workspace=sales"));
        assert!(!never_proxy("/cli/activity/events"));

        assert!(!allowlisted_ws("/cli/sessions/events"));
        assert!(!allowlisted_ws("/cli/sessions/events?path=/tmp/sales"));
        assert!(never_proxy("/cli/sessions/events"));
        assert!(!allowlisted_ws("/cli/awareness/subscribe"));
        assert!(!allowlisted_ws("/cli/ops/stream"));
        assert!(!allowlisted_http("GET", "/cli/sessions/events"));
        assert!(!allowlisted_http("GET", "/cli/awareness/subscribe"));
        assert!(!allowlisted_http("GET", "/cli/ops/stream"));
    }

    /// T2 (prd-app-heartbeats-surface-v1 AH5–AH7): exactly four read pairs
    /// and six POST pairs; every other heartbeat and power route in the
    /// route table stays off the helper.
    #[test]
    fn heartbeat_allowlist_is_exact_and_walks_the_route_table() {
        let reads = [
            "/cli/heartbeat/list",
            "/cli/heartbeat/show",
            "/cli/heartbeat/status",
            "/cli/heartbeat/fires-list",
        ];
        let writes = [
            "/cli/heartbeat/add",
            "/cli/heartbeat/edit",
            "/cli/heartbeat/enable",
            "/cli/heartbeat/rename",
            "/cli/heartbeat/archive",
            "/cli/heartbeat/fire",
        ];
        for p in reads {
            assert!(allowlisted_http("GET", p), "{p}");
            assert!(allowlisted_http("GET", &format!("{p}?workspace=sales")), "{p}");
            assert!(!allowlisted_http("POST", p), "POST {p} must not pass");
        }
        for p in writes {
            assert!(allowlisted_http("POST", p), "{p}");
            assert!(!allowlisted_http("GET", p), "GET {p} must not pass");
            assert!(!allowlisted_ws(p), "{p} is not a socket");
        }
        let mut walked = 0;
        for r in crate::routes::route_policy::ROUTES {
            let is_hb = r.path.starts_with("/cli/heartbeat") || r.path.starts_with("/cli/power");
            if !is_hb {
                continue;
            }
            walked += 1;
            let get_ok = allowlisted_http("GET", r.path);
            let post_ok = allowlisted_http("POST", r.path);
            if reads.contains(&r.path) {
                assert!(get_ok && !post_ok, "{} read pair", r.path);
            } else if writes.contains(&r.path) {
                assert!(post_ok && !get_ok, "{} write pair", r.path);
            } else {
                assert!(
                    !get_ok && !post_ok && !allowlisted_ws(r.path),
                    "{} must never be allowlisted (AH7)",
                    r.path
                );
            }
        }
        assert!(walked >= 25, "walked only {walked} heartbeat/power routes");
        for p in [
            "/cli/heartbeat/scheduler-status",
            "/cli/heartbeat/remove",
            "/cli/heartbeat/launch",
            "/cli/heartbeat/unarchive",
            "/cli/heartbeat/list-archived",
            "/cli/heartbeat/set-session",
            "/cli/heartbeat/wake",
            "/cli/heartbeat-log",
            "/cli/scheduler-tick",
        ] {
            assert!(!allowlisted_http("GET", p), "{p}");
            assert!(!allowlisted_http("POST", p), "{p}");
        }
    }

    #[test]
    fn ws_required_param_names_each_socket_ga1() {
        assert_eq!(
            ws_required_param("/cli/overlay/events"),
            Some("conversation")
        );
        assert_eq!(ws_required_param("/cli/fs/events"), Some("workspace"));
        assert_eq!(
            ws_required_param("/cli/activity/events?workspace=sales"),
            Some("workspace")
        );
        assert_eq!(ws_required_param("/cli/activity/events"), Some("workspace"));
        assert_eq!(ws_required_param("/cli/sessions/events"), None);
        assert_eq!(ws_required_param("/cli/activity/events/foo"), None);
        assert_eq!(ws_required_param("/cli/awareness/subscribe"), None);
        for p in [
            "/cli/overlay/events",
            "/cli/fs/events",
            "/cli/activity/events",
            "/cli/sessions/events",
            "/cli/activity/events/foo",
            "/cli/awareness/subscribe",
            "/cli/ops/stream",
            "/cli/grid",
            "/events",
        ] {
            assert_eq!(
                allowlisted_ws(p),
                ws_required_param(p).is_some(),
                "allowlisted_ws and ws_required_param disagree on {p}"
            );
        }
    }

    #[test]
    fn query_has_param_checks_the_key_not_a_substring_ga2() {
        assert!(query_has_param("workspace=a", "workspace"));
        assert!(query_has_param("x=1&workspace=a", "workspace"));
        assert!(!query_has_param("xworkspace=a", "workspace"));
        assert!(!query_has_param("workspace=", "workspace"));
        assert!(!query_has_param("workspace", "workspace"));
        assert!(!query_has_param("conversation=a", "workspace"));
        assert!(!query_has_param("", "workspace"));
        assert!(query_has_param("conversation=c1", "conversation"));
    }

    #[test]
    fn login_html_uses_root_file_else_bundled_never_404() {
        let title = format!("Sign in — {}", k2_core::brand::PRODUCT_NAME);
        let bundled = login_static_bytes(None);
        let bundled_s = String::from_utf8_lossy(&bundled);
        assert!(
            bundled_s.contains(&title),
            "no --root must be bundled: {bundled_s}"
        );

        let dir = std::env::temp_dir().join(format!(
            "k2-skin-login-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("temp skin dir");
        // The gateway holds its folder resolved (`AppRoot`), as it starts.
        let app_root = AppRoot::resolve(&dir).expect("the App's folder");
        let missing = login_static_bytes(Some(&app_root));
        let missing_s = String::from_utf8_lossy(&missing);
        assert!(
            missing_s.contains(&title),
            "missing login.html must stay bundled, never 404: {missing_s}"
        );
        assert_eq!(missing, bundled);

        let custom = "<!DOCTYPE html><title>Custom Skin Login 2.1</title>";
        std::fs::write(dir.join("login.html"), custom).expect("write login.html");
        let served = login_static_bytes(Some(&app_root));
        let served_s = String::from_utf8_lossy(&served);
        assert!(
            served_s.contains("Custom Skin Login 2.1"),
            "present login.html must be served: {served_s}"
        );
        assert!(
            !served_s.contains(&title),
            "custom login must not be the bundled title: {served_s}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn static_and_json_headers_are_no_store() {
        let lines = FramePolicy::app_default().header_lines();
        let h = http_headers("200 OK", "text/javascript; charset=utf-8", 12, &lines);
        assert!(h.contains("Cache-Control: no-store"), "{h}");
        assert!(h.contains("Content-Type: text/javascript; charset=utf-8"), "{h}");
        assert!(h.contains(&lines), "{h}");
        assert!(h.ends_with("Connection: close\r\n\r\n"), "{h}");
    }

    #[test]
    fn login_path_is_static_and_not_never_proxy() {
        assert!(is_static_path("/login"));
        assert!(!never_proxy("/login"));
        assert_eq!(
            include_str!("login.html").contains("Sign in"),
            true,
            "bundled GET /login must be a form, not a 404"
        );
    }

    #[test]
    fn reset_path_is_static_and_not_never_proxy() {
        assert!(is_static_path("/reset"));
        assert!(!never_proxy("/reset"));
        let bundled = reset_static_bytes(None);
        let bundled_s = String::from_utf8_lossy(&bundled);
        assert!(
            bundled_s.contains("Reset password"),
            "no --root must be bundled: {bundled_s}"
        );
        assert!(
            bundled_s.contains("/cli/skin/password/reset"),
            "page POSTs consume body, not ?token=: {bundled_s}"
        );
        assert!(
            !bundled_s.contains("/cli/skin/password/reset?"),
            "consume must not put token on the URL: {bundled_s}"
        );
        assert!(
            bundled_s.contains("k2skn_"),
            "leak check must refuse k2skn_ in the response"
        );

        let dir = std::env::temp_dir().join(format!(
            "k2-skin-reset-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("temp skin dir");
        let app_root = AppRoot::resolve(&dir).expect("the App's folder");
        let missing = reset_static_bytes(Some(&app_root));
        let missing_s = String::from_utf8_lossy(&missing);
        assert!(
            missing_s.contains("Reset password"),
            "missing reset.html must stay bundled, never 404: {missing_s}"
        );
        assert_eq!(missing, bundled);
        let custom = "<!DOCTYPE html><title>Custom Skin Reset</title>";
        std::fs::write(dir.join("reset.html"), custom).expect("write reset.html");
        let served = reset_static_bytes(Some(&app_root));
        let served_s = String::from_utf8_lossy(&served);
        assert!(
            served_s.contains("Custom Skin Reset"),
            "present reset.html must be served: {served_s}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cookie_name_is_k2_skin_ui_not_session() {
        assert_eq!(COOKIE_NAME, "k2_skin_ui");
        assert_ne!(COOKIE_NAME, "k2_skin_session");
        assert_eq!(SECURE_COOKIE_NAME, "__Host-k2_skin_ui");
        assert_eq!(cookie_name(true), SECURE_COOKIE_NAME);
        assert_eq!(cookie_name(false), COOKIE_NAME);
        let v = set_cookie_value("abc", false);
        assert_eq!(
            v,
            "k2_skin_ui=abc; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800",
            "loopback/dev cookie"
        );
        let s = set_cookie_value("abc", true);
        assert_eq!(
            s,
            "__Host-k2_skin_ui=abc; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800; Secure"
        );
        assert_eq!(
            session_max_age_secs(),
            k2_core::connect_users::session_ttl_days() * 86_400,
            "cookie Max-Age is the session pass TTL"
        );
        assert_eq!(
            clear_cookie_value(true),
            "__Host-k2_skin_ui=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0; Secure"
        );
        assert!(!v.contains("k2skn_"));
    }

    // ---- Origin predicate (security-review-app-cookie-csrf-v1 §7.5) ----

    fn req(method: &str, extra: &str) -> String {
        format!("{method} /cli/thread/post HTTP/1.1\r\n{extra}\r\n")
    }

    #[test]
    fn origin_check_applies_to_writes_and_upgrades_only() {
        assert!(!needs_origin_check("GET", false));
        assert!(!needs_origin_check("HEAD", false));
        assert!(!needs_origin_check("get", false));
        assert!(needs_origin_check("GET", true), "every upgrade");
        for m in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS", "post", "FOO"] {
            assert!(needs_origin_check(m, false), "{m}");
        }
    }

    #[test]
    fn origin_predicate_matrix() {
        let ok = |extra: &str| check_request_origin(&req("POST", extra));
        // Same origin, default port in Host or Origin either way, any case.
        assert_eq!(ok("Host: a.b.k2.dev\r\nOrigin: https://a.b.k2.dev\r\n"), Ok(()));
        assert_eq!(ok("Host: a.b.k2.dev:443\r\nOrigin: https://a.b.k2.dev\r\n"), Ok(()));
        assert_eq!(ok("Host: a.b.k2.dev\r\nOrigin: https://a.b.k2.dev:443\r\n"), Ok(()));
        assert_eq!(ok("Host: A.B.K2.DEV\r\nOrigin: HTTPS://a.b.k2.dev\r\n"), Ok(()));
        assert_eq!(ok("host: a.b.k2.dev\r\norigin: https://A.b.k2.dev\r\n"), Ok(()));
        assert_eq!(ok("Host: a.b.k2.dev:8443\r\nOrigin: https://a.b.k2.dev:8443\r\n"), Ok(()));
        // Port mismatch.
        assert_eq!(
            ok("Host: a.b.k2.dev:8443\r\nOrigin: https://a.b.k2.dev\r\n"),
            Err(OriginRefusal::ForeignOrigin)
        );
        // Trailing dot is a different string: refused (fail closed).
        assert_eq!(
            ok("Host: a.b.k2.dev\r\nOrigin: https://a.b.k2.dev.\r\n"),
            Err(OriginRefusal::ForeignOrigin)
        );
        // Sibling on the same site.
        assert_eq!(
            ok("Host: a.b.k2.dev\r\nOrigin: https://evil.k2.dev\r\n"),
            Err(OriginRefusal::ForeignOrigin)
        );
        assert_eq!(
            ok("Host: a.b.k2.dev\r\nOrigin: https://a.b.k2.dev.evil.com\r\n"),
            Err(OriginRefusal::ForeignOrigin)
        );
        // http on a non-loopback Host behind the tunnel: refused.
        assert_eq!(
            ok("Host: a.b.k2.dev\r\nOrigin: http://a.b.k2.dev\r\n"),
            Err(OriginRefusal::ForeignOrigin)
        );
        // ...unless a plain-http front says so.
        assert_eq!(
            ok("Host: 10.0.0.5:38471\r\nX-Forwarded-Proto: http\r\nOrigin: http://10.0.0.5:38471\r\n"),
            Ok(())
        );
        // Origin with a path, userinfo, query, or a list.
        for o in [
            "https://a.b.k2.dev/",
            "https://a.b.k2.dev/x",
            "https://u@a.b.k2.dev",
            "https://a.b.k2.dev?x",
            "https://a.b.k2.dev, https://a.b.k2.dev",
            "a.b.k2.dev",
            "ftp://a.b.k2.dev",
            "https://",
        ] {
            assert_eq!(
                ok(&format!("Host: a.b.k2.dev\r\nOrigin: {o}\r\n")),
                Err(OriginRefusal::ForeignOrigin),
                "{o}"
            );
        }
        // Several Origin headers.
        assert_eq!(
            ok("Host: a.b.k2.dev\r\nOrigin: https://a.b.k2.dev\r\nOrigin: https://a.b.k2.dev\r\n"),
            Err(OriginRefusal::MultipleOrigin)
        );
        // Empty Origin value is not "absent".
        assert_eq!(
            ok("Host: a.b.k2.dev\r\nOrigin: \r\n"),
            Err(OriginRefusal::ForeignOrigin)
        );
        // Missing or doubled Host with an Origin.
        assert_eq!(ok("Origin: https://a.b.k2.dev\r\n"), Err(OriginRefusal::BadHost));
        assert_eq!(
            ok("Host: a.b.k2.dev\r\nHost: evil.k2.dev\r\nOrigin: https://a.b.k2.dev\r\n"),
            Err(OriginRefusal::BadHost)
        );
        // Loopback dev: http and https, any loopback spelling.
        for (host, origin) in [
            ("127.0.0.1:38480", "http://127.0.0.1:38480"),
            ("127.0.0.1:38480", "https://127.0.0.1:38480"),
            ("localhost:5173", "http://localhost:5173"),
            ("[::1]:9000", "http://[::1]:9000"),
            ("app.localhost:9000", "http://app.localhost:9000"),
        ] {
            assert_eq!(
                ok(&format!("Host: {host}\r\nOrigin: {origin}\r\n")),
                Ok(()),
                "{host} {origin}"
            );
        }
        assert_eq!(
            ok("Host: 127.0.0.1:38480\r\nOrigin: http://127.0.0.1:9999\r\n"),
            Err(OriginRefusal::ForeignOrigin)
        );
        assert_eq!(
            ok("Host: 127.0.0.1:38480\r\nOrigin: http://localhost:38480\r\n"),
            Err(OriginRefusal::ForeignOrigin),
            "localhost and 127.0.0.1 are different origins"
        );
    }

    #[test]
    fn sec_fetch_site_and_null_origin_rules() {
        let ok = |extra: &str| check_request_origin(&req("POST", extra));
        let h = "Host: a.b.k2.dev\r\n";
        // No Origin from a browser (it sent Sec-Fetch-Site): refused, even
        // same-origin (0.47.0, E5: a browser always sends Origin here).
        assert_eq!(ok(&format!("{h}Sec-Fetch-Site: same-origin\r\n")), Err(OriginRefusal::MissingOrigin));
        assert_eq!(ok(&format!("{h}Sec-Fetch-Site: none\r\n")), Err(OriginRefusal::MissingOrigin));
        assert_eq!(
            ok(&format!("{h}Cookie: k2_skin_ui=abc\r\nSec-Fetch-Site: same-origin\r\n")),
            Err(OriginRefusal::MissingOrigin)
        );
        assert_eq!(ok(&format!("{h}Origin: https://a.b.k2.dev\r\nSec-Fetch-Site: same-origin\r\n")), Ok(()));
        // Ruling 2: a write riding the session cookie with no Origin is
        // refused even with no fetch headers at all; without the cookie (a
        // server caller, /login) it still passes.
        for cookie in ["Cookie: __Host-k2_skin_ui=abc\r\n", "Cookie: k2_skin_ui=abc\r\n", "Cookie: a=1; __Host-k2_skin_ui=abc; b=2\r\n"] {
            assert_eq!(ok(&format!("{h}{cookie}")), Err(OriginRefusal::MissingOrigin), "{cookie:?}");
            assert_eq!(ok(&format!("{h}{cookie}Origin: https://a.b.k2.dev\r\n")), Ok(()), "{cookie:?} with its Origin");
        }
        assert_eq!(ok(h), Ok(()), "no cookie, no browser headers: a server caller");
        assert_eq!(ok(&format!("{h}Cookie: other=1\r\n")), Ok(()), "another cookie is not this helper's session");
        assert_eq!(
            ok(&format!("{h}Sec-Fetch-Site: same-site\r\n")),
            Err(OriginRefusal::SecFetchSiteForeign)
        );
        assert_eq!(
            ok(&format!("{h}Sec-Fetch-Site: cross-site\r\n")),
            Err(OriginRefusal::SecFetchSiteForeign)
        );
        assert_eq!(
            ok(&format!("{h}Sec-Fetch-Site: same-origin\r\nSec-Fetch-Site: same-origin\r\n")),
            Err(OriginRefusal::MultipleSecFetchSite)
        );
        // A matching Origin does not excuse a foreign Sec-Fetch-Site.
        assert_eq!(
            ok(&format!("{h}Origin: https://a.b.k2.dev\r\nSec-Fetch-Site: cross-site\r\n")),
            Err(OriginRefusal::SecFetchSiteForeign)
        );
        // A same-origin Sec-Fetch-Site does not excuse a foreign Origin.
        assert_eq!(
            ok(&format!("{h}Origin: https://evil.k2.dev\r\nSec-Fetch-Site: same-origin\r\n")),
            Err(OriginRefusal::ForeignOrigin)
        );
        // Origin: null — refused alone, allowed when the browser vouches.
        assert_eq!(
            ok(&format!("{h}Origin: null\r\n")),
            Err(OriginRefusal::NullOriginWithoutSecFetch)
        );
        assert_eq!(
            ok(&format!("{h}Origin: null\r\nSec-Fetch-Site: cross-site\r\n")),
            Err(OriginRefusal::SecFetchSiteForeign)
        );
        assert_eq!(ok(&format!("{h}Origin: null\r\nSec-Fetch-Site: same-origin\r\n")), Ok(()));
        // Server-caller rule: no browser signal and no session cookie → allowed;
        // with the cookie, an Origin is needed (ruling 2).
        assert_eq!(ok(h), Ok(()));
        assert_eq!(ok(&format!("{h}Cookie: k2_skin_ui=abc\r\n")), Err(OriginRefusal::MissingOrigin));
    }

    #[test]
    fn scheme_and_secure_follow_host_and_explicit_front() {
        let sec = |extra: &str| request_is_secure(&req("POST", extra));
        assert!(sec("Host: a.b.k2.dev\r\n"), "tunnel default is https");
        assert!(sec("Host: app.customer.com\r\n"));
        assert!(sec(""), "no Host: assume https");
        assert!(!sec("Host: 127.0.0.1:38480\r\n"), "loopback dev");
        assert!(!sec("Host: localhost:5173\r\n"));
        assert!(sec("Host: 127.0.0.1:38480\r\nX-Forwarded-Proto: https\r\n"));
        assert!(!sec("Host: 10.0.0.5:38471\r\nX-Forwarded-Proto: http\r\n"));
        assert!(sec("Host: a.b.k2.dev\r\nX-Forwarded-Proto: https, http\r\n"));
        assert!(sec("Host: a.b.k2.dev\r\nX-Forwarded-Proto: bogus\r\n"));
    }

    #[test]
    fn cors_headers_are_recognised_any_case() {
        assert!(is_cors_header("Access-Control-Allow-Origin: *"));
        assert!(is_cors_header("access-control-expose-headers: *"));
        assert!(is_cors_header("ACCESS-CONTROL-ALLOW-CREDENTIALS: true"));
        assert!(!is_cors_header("Content-Type: application/json"));
        assert!(!is_cors_header("X-Access-Control: no"));
        let lines = FramePolicy::app_default().header_lines();
        let h = strip_cors_from_head(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
            &lines,
        );
        assert_eq!(h, "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n");
        // A refused upgrade is a plain reply: the daemon's framing lines are
        // replaced by this App's policy, never doubled.
        let h = strip_cors_from_head(
            "HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\nContent-Security-Policy: frame-ancestors 'self'\r\nx-frame-options: SAMEORIGIN\r\nAccess-Control-Allow-Origin: *\r\n\r\n",
            &lines,
        );
        assert_eq!(
            h,
            format!("HTTP/1.1 403 Forbidden\r\nContent-Type: application/json\r\n{lines}\r\n")
        );
    }

    #[test]
    fn route_tables_drive_the_allowlists() {
        // The table is the allowlist: every row passes, case-insensitive
        // method, and nothing outside it does.
        for (m, p) in HTTP_ALLOWLIST {
            assert!(allowlisted_http(m, p), "{m} {p}");
            assert!(allowlisted_http(&m.to_ascii_lowercase(), p), "{m} {p}");
        }
        assert!(HTTP_ALLOWLIST.iter().any(|(m, _)| *m == "POST"));
        for (p, param) in WS_ALLOWLIST {
            assert_eq!(ws_required_param(p), Some(*param));
        }
    }

    // ---- Stand-in upstream + live helper (no daemon, no real data) ----

    use std::sync::Mutex as StdMutex;

    struct Stub {
        port: u16,
        /// `METHOD /path?query` of every request the helper sent upstream.
        seen: Arc<StdMutex<Vec<String>>>,
    }

    impl Stub {
        fn seen(&self) -> Vec<String> {
            self.seen.lock().expect("stub log").clone()
        }
    }

    const STUB_PASS: &str = "k2skn_stubpassnotreal0000000000";

    /// A fake daemon: `/cli/skin/login` hands out a fake pass; upgrades get
    /// a 101 with CORS headers; everything else 200 JSON with the daemon's
    /// CORS headers so stripping can be observed.
    async fn start_stub() -> Stub {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("stub bind");
        let port = listener.local_addr().expect("stub addr").port();
        let seen = Arc::new(StdMutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut s, _)) = listener.accept().await else { return };
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buf = [0u8; 4096];
                    let end = loop {
                        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i + 4;
                        }
                        match s.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => raw.extend_from_slice(&buf[..n]),
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
                    let clen = header_value(&head, "content-length")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(0);
                    while raw.len() - end < clen {
                        match s.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => raw.extend_from_slice(&buf[..n]),
                        }
                    }
                    let first = head.lines().next().unwrap_or("").to_string();
                    let mut parts = first.split_whitespace();
                    let line = format!(
                        "{} {}",
                        parts.next().unwrap_or(""),
                        parts.next().unwrap_or("")
                    );
                    log.lock().expect("stub log").push(line.clone());
                    let resp = if header_has_upgrade(&head) {
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: stub\r\nAccess-Control-Allow-Origin: *\r\n\r\n".to_string()
                    } else {
                        let body = if line.starts_with("POST /cli/skin/login") {
                            format!(r#"{{"ok":true,"token":"{STUB_PASS}","username":"stub"}}"#)
                        } else {
                            r#"{"ok":true}"#.to_string()
                        };
                        // A request naming `passthrough` gets an upstream
                        // `__Host-` cookie to carry back unchanged.
                        let upstream_cookie = if line.contains("passthrough") { STUB_HOST_COOKIE_LINE } else { "" };
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Expose-Headers: *\r\nAccess-Control-Allow-Credentials: true\r\nX-Stub: yes\r\n{upstream_cookie}{}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            k2_core::frame_policy::CONNECT_HEADER_LINES,
                            body.len()
                        )
                    };
                    let _ = s.write_all(resp.as_bytes()).await;
                    let _ = s.flush().await;
                });
            }
        });
        Stub { port, seen }
    }

    async fn start_helper(upstream_port: u16) -> u16 {
        start_helper_with(upstream_port, None, &FramePolicy::app_default()).await
    }

    async fn start_helper_with(upstream_port: u16, root: Option<PathBuf>, frame: &FramePolicy) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("helper bind");
        let port = listener.local_addr().expect("helper addr").port();
        let gw = Arc::new(Gateway {
            upstream_host: format!("127.0.0.1:{upstream_port}"),
            app: TEST_APP_ID.to_string(),
            // As `serve` does: the folder resolved once, at start.
            root: root.map(|r| AppRoot::resolve(&r).expect("the App's folder")),
            sessions: Mutex::new(HashMap::new()),
            frame_lines: frame.header_lines(),
        });
        tokio::spawn(async move {
            let _ = serve_listener(listener, gw).await;
        });
        port
    }

    struct Reply {
        status: u16,
        head: String,
        body: String,
    }

    /// One raw request; reads until the helper closes (it always does).
    async fn send(port: u16, method: &str, target: &str, headers: &str, body: &str) -> Reply {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.expect("connect helper");
        let req = if body.is_empty() && (method == "GET" || method == "HEAD") {
            format!("{method} {target} HTTP/1.1\r\n{headers}\r\n")
        } else {
            format!(
                "{method} {target} HTTP/1.1\r\n{headers}Content-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        s.write_all(req.as_bytes()).await.expect("write helper");
        let mut raw = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut raw))
            .await
            .expect("helper must answer and close within 10s")
            .expect("read helper");
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (head, body) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("no HTTP head from helper: {text:?}"));
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or_else(|| panic!("bad status line: {head:?}"));
        Reply {
            status,
            head: head.to_string(),
            body: body.to_string(),
        }
    }

    fn set_cookie_of(r: &Reply) -> Option<String> {
        header_values(&format!("{}\r\n", r.head), "set-cookie")
            .first()
            .map(|v| v.to_string())
    }

    const APP: &str = "app.acme.k2.dev";
    const SAME: &str = "Origin: https://app.acme.k2.dev\r\n";

    /// Log in with a same-origin Origin; returns `Cookie: …` header line.
    async fn login(helper: u16) -> String {
        let r = send(
            helper,
            "POST",
            "/login",
            &format!("Host: {APP}\r\n{SAME}"),
            r#"{"username":"stub","password":"not-a-real-password"}"#,
        )
        .await;
        assert_eq!(r.status, 200, "same-origin login: {}", r.body);
        assert!(!r.body.contains("k2skn_"), "{}", r.body);
        let sc = set_cookie_of(&r).expect("Set-Cookie on login");
        let sid = sc
            .strip_prefix("__Host-k2_skin_ui=")
            .and_then(|v| v.split(';').next())
            .expect("__Host-k2_skin_ui value")
            .to_string();
        format!("Cookie: __Host-k2_skin_ui={sid}\r\n")
    }

    /// Every state-changing route the helper knows, from its own tables.
    fn mutating_routes() -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = HTTP_ALLOWLIST
            .iter()
            .filter(|(m, _)| *m != "GET" && *m != "HEAD")
            .map(|(m, p)| (m.to_string(), p.to_string()))
            .collect();
        for p in GATEWAY_POST_ROUTES {
            if !v.iter().any(|(_, vp)| vp == p) {
                v.push(("POST".into(), p.to_string()));
            }
        }
        v
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_refuses_cross_origin_writes_and_upstream_never_called() {
        let stub = start_stub().await;
        let helper = start_helper(stub.port).await;
        let routes = mutating_routes();
        // 1 thread/post … heartbeat/fire + /login + /logout + reset.
        assert!(routes.len() >= 30, "walked only {} routes", routes.len());
        assert!(routes.iter().any(|(_, p)| p == "/login"));
        assert!(routes.iter().any(|(_, p)| p == "/logout"));
        assert!(routes.iter().any(|(_, p)| p == "/cli/skin/password/reset"));
        let cookie = login(helper).await;
        let foreign_cases = [
            "Origin: https://evil.k2.dev\r\n",
            "Origin: https://evil.k2.dev\r\nSec-Fetch-Site: same-site\r\n",
            "Origin: null\r\n",
            "Sec-Fetch-Site: cross-site\r\n",
            "Sec-Fetch-Site: same-site\r\n",
            "Origin: http://app.acme.k2.dev\r\n",
            // A browser's write with no Origin (0.47.0, E5).
            "Sec-Fetch-Site: same-origin\r\n",
            // A write riding the session cookie with no Origin and no fetch
            // headers at all (ruling 2).
            "",
        ];
        for (m, p) in &routes {
            for bad in foreign_cases {
                let before = stub.seen();
                let r = send(
                    helper,
                    m,
                    &format!("{p}?addr=room"),
                    &format!("Host: {APP}\r\n{cookie}{bad}"),
                    r#"{"username":"stub","password":"x","addr":"room","text":"hi"}"#,
                )
                .await;
                assert_eq!(r.status, 403, "{m} {p} with {bad:?}: {}", r.body);
                assert_eq!(r.body, CROSS_ORIGIN_REFUSED_JSON, "{m} {p}");
                assert!(
                    set_cookie_of(&r).is_none(),
                    "a refusal must not set or clear the cookie: {m} {p}"
                );
                assert_eq!(
                    stub.seen(),
                    before,
                    "{m} {p} with {bad:?} must not reach the upstream"
                );
            }
        }
        // The session survived every refused /logout and password change.
        let still = send(
            helper,
            "POST",
            "/cli/thread/post",
            &format!("Host: {APP}\r\n{cookie}{SAME}"),
            r#"{"addr":"room","text":"still here"}"#,
        )
        .await;
        assert_eq!(still.status, 200, "session must survive refused logouts: {}", still.body);
        // An unknown POST is refused as cross-origin too, before routing.
        let unknown = send(
            helper,
            "POST",
            "/cli/not/a/route",
            &format!("Host: {APP}\r\n{cookie}Origin: https://evil.k2.dev\r\n"),
            "{}",
        )
        .await;
        assert_eq!(unknown.status, 403, "{}", unknown.body);
        assert_eq!(unknown.body, CROSS_ORIGIN_REFUSED_JSON);
    }

    /// An upstream `__Host-` Set-Cookie line, for the pass-through test.
    const STUB_HOST_COOKIE_LINE: &str = "Set-Cookie: __Host-k2_skin_session=k2skn_up.v; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=600\r\n";

    /// Ruling 3, the seam in this repo: the helper hands an upstream
    /// `__Host-` Set-Cookie to the browser byte for byte (no `Domain`
    /// added, `Path=/` kept). The edge in front of it is another repo's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_upstream_host_cookie_passes_through_unchanged() {
        let stub = start_stub().await;
        let helper = start_helper(stub.port).await;
        let cookie = login(helper).await;
        let r = send(
            helper,
            "POST",
            "/cli/thread/post?addr=room&passthrough=1",
            &format!("Host: {APP}\r\n{cookie}{SAME}"),
            r#"{"addr":"room","text":"hi"}"#,
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let want = STUB_HOST_COOKIE_LINE.trim_end_matches("\r\n");
        let lines: Vec<&str> = r.head.split("\r\n").filter(|l| l.to_ascii_lowercase().starts_with("set-cookie:")).collect();
        assert_eq!(lines, [want], "{}", r.head);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_same_origin_writes_reach_upstream_without_cors() {
        let stub = start_stub().await;
        let helper = start_helper(stub.port).await;
        let ok_cases = [
            SAME.to_string(),
            "Origin: https://app.acme.k2.dev:443\r\nSec-Fetch-Site: same-origin\r\n".to_string(),
            "Origin: null\r\nSec-Fetch-Site: same-origin\r\n".to_string(),
        ];
        for (m, p) in mutating_routes() {
            if p == "/login" || p == "/logout" || p == "/cli/skin/password/change" {
                continue; // session-changing; covered below
            }
            for good in &ok_cases {
                let cookie = login(helper).await;
                let before = stub.seen().len();
                let r = send(
                    helper,
                    &m,
                    &format!("{p}?addr=room"),
                    &format!("Host: {APP}\r\n{cookie}{good}"),
                    r#"{"addr":"room","text":"hi"}"#,
                )
                .await;
                assert_eq!(r.status, 200, "{m} {p} with {good:?}: {}", r.body);
                let after = stub.seen();
                assert_eq!(after.len(), before + 1, "{m} {p} must reach upstream once");
                // Proxied routes keep the query; the helper's own reset
                // route calls the daemon on the bare path.
                let want = if GATEWAY_POST_ROUTES.contains(&p.as_str()) {
                    format!("{m} {p}")
                } else {
                    format!("{m} {p}?addr=room")
                };
                assert_eq!(after.last().expect("upstream line"), &want, "{m} {p}");
                let lower = r.head.to_ascii_lowercase();
                assert!(
                    !lower.contains("access-control-"),
                    "CORS headers must be stripped: {}",
                    r.head
                );
                if !GATEWAY_POST_ROUTES.contains(&p.as_str()) {
                    assert!(r.head.contains("X-Stub: yes"), "other headers kept: {}", r.head);
                }
            }
        }
        // Password change and logout, same origin: reach upstream and clear
        // the cookie with Secure (non-loopback Host).
        for p in ["/cli/skin/password/change", "/logout"] {
            let cookie = login(helper).await;
            let before = stub.seen().len();
            let r = send(
                helper,
                "POST",
                p,
                &format!("Host: {APP}\r\n{cookie}{SAME}"),
                r#"{"oldPassword":"x","password":"y"}"#,
            )
            .await;
            assert_eq!(r.status, 200, "{p}: {}", r.body);
            assert_eq!(stub.seen().len(), before + 1, "{p} upstream once");
            assert_eq!(
                set_cookie_of(&r).expect("clear cookie"),
                "__Host-k2_skin_ui=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0; Secure",
                "{p}"
            );
            let gone = send(
                helper,
                "POST",
                "/cli/thread/post",
                &format!("Host: {APP}\r\n{cookie}{SAME}"),
                "{}",
            )
            .await;
            assert_eq!(gone.status, 401, "{p} ends the session: {}", gone.body);
        }
        // Reads are not origin-gated (credentialed CORS reads fail anyway).
        let cookie = login(helper).await;
        let read = send(
            helper,
            "GET",
            "/cli/thread?addr=room",
            &format!("Host: {APP}\r\n{cookie}Origin: https://evil.k2.dev\r\n"),
            "",
        )
        .await;
        assert_eq!(read.status, 200, "{}", read.body);
        assert!(!read.head.to_ascii_lowercase().contains("access-control-"), "{}", read.head);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_websocket_origin_and_cors() {
        let stub = start_stub().await;
        let helper = start_helper(stub.port).await;
        let cookie = login(helper).await;
        let up = "Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n";
        // The App-pass-only recording feed is in the shared socket table
        // but never served by the helper; it must stay walked here.
        assert!(
            WS_ALLOWLIST.iter().any(|(p, _)| *p == "/cli/sew/app/recordings/events" && never_proxy(p)),
            "the recording feed is App-facing and never through the helper"
        );
        let mut served = 0;
        for (p, param) in WS_ALLOWLIST {
            let target = format!("{p}?{param}=room");
            for bad in [
                "Origin: https://evil.k2.dev\r\n",
                "Origin: null\r\n",
                "Origin: https://app.acme.k2.dev\r\nSec-Fetch-Site: cross-site\r\n",
            ] {
                let before = stub.seen();
                let r = send(helper, "GET", &target, &format!("Host: {APP}\r\n{cookie}{up}{bad}"), "")
                    .await;
                assert_eq!(r.status, 403, "{p} {bad:?}: {}", r.body);
                assert_eq!(r.body, CROSS_ORIGIN_REFUSED_JSON);
                assert_eq!(stub.seen(), before, "{p} {bad:?} must not dial upstream");
            }
            let before = stub.seen().len();
            let r = send(helper, "GET", &target, &format!("Host: {APP}\r\n{cookie}{up}{SAME}"), "")
                .await;
            if never_proxy(p) {
                // An App-pass-only socket: refused from the App's own
                // origin too, before any upstream dial.
                assert_eq!(r.status, 403, "{p} same origin is still never proxied: {}", r.body);
                assert_eq!(r.body, GATEWAY_FORBIDDEN_JSON, "{p}");
                assert_eq!(stub.seen().len(), before, "{p} must not dial upstream");
                continue;
            }
            served += 1;
            assert_eq!(r.status, 101, "{p} same origin: {}", r.head);
            assert!(
                !r.head.to_ascii_lowercase().contains("access-control-"),
                "101 must not carry CORS: {}",
                r.head
            );
            assert!(r.head.contains("Sec-WebSocket-Accept: stub"), "{}", r.head);
            assert_eq!(stub.seen().len(), before + 1, "{p} dialled once");
        }
        assert!(served >= 6, "the helper served only {served} sockets");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_cookie_attributes_by_host() {
        let stub = start_stub().await;
        let helper = start_helper(stub.port).await;
        let body = r#"{"username":"stub","password":"not-a-real-password"}"#;
        let max_age = session_max_age_secs();
        for (host, origin, xfp, secure) in [
            (APP, "https://app.acme.k2.dev", "", true),
            ("app.customer.example", "https://app.customer.example", "", true),
            ("127.0.0.1:38480", "http://127.0.0.1:38480", "", false),
            ("localhost:38480", "http://localhost:38480", "", false),
            ("127.0.0.1:38480", "https://127.0.0.1:38480", "X-Forwarded-Proto: https\r\n", true),
        ] {
            let r = send(
                helper,
                "POST",
                "/login",
                &format!("Host: {host}\r\nOrigin: {origin}\r\n{xfp}"),
                body,
            )
            .await;
            assert_eq!(r.status, 200, "{host}: {}", r.body);
            let sc = set_cookie_of(&r).expect("Set-Cookie");
            let name = if secure { "__Host-k2_skin_ui" } else { "k2_skin_ui" };
            let sid = sc
                .strip_prefix(&format!("{name}="))
                .and_then(|v| v.split(';').next())
                .expect("sid");
            let mut want =
                format!("{name}={sid}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}");
            if secure {
                want.push_str("; Secure");
            }
            assert_eq!(sc, want, "{host}");
            assert!(!sc.contains("Domain"), "host-only: {sc}");
        }
        assert_eq!(max_age, 7 * 86_400, "pass TTL is 7 days today");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_expired_session_is_dropped() {
        let stub = start_stub().await;
        let gw = Gateway {
            upstream_host: format!("127.0.0.1:{}", stub.port),
            app: TEST_APP_ID.to_string(),
            root: None,
            sessions: Mutex::new(HashMap::new()),
            frame_lines: FramePolicy::app_default().header_lines(),
        };
        gw.sessions.lock().await.insert(
            "old".into(),
            Session {
                token: STUB_PASS.into(),
                expires: Instant::now() - Duration::from_secs(1),
            },
        );
        gw.sessions.lock().await.insert(
            "new".into(),
            Session {
                token: STUB_PASS.into(),
                expires: Instant::now() + Duration::from_secs(60),
            },
        );
        assert_eq!(session_token(&gw, "old").await, None);
        assert!(!gw.sessions.lock().await.contains_key("old"), "expired entry removed");
        assert_eq!(session_token(&gw, "new").await.as_deref(), Some(STUB_PASS));
    }

    #[test]
    fn helper_argv_does_not_embed_cmd_shell() {
        let a = helper_argv(8788, 4242, None, &FramePolicy::app_default(), TEST_APP_ID);
        assert_eq!(a[0], "--skin-gateway");
        // S24-8: the App travels explicitly and parses back.
        let j = a.iter().position(|s| s == "--app").expect("--app");
        assert_eq!(a[j + 1], TEST_APP_ID);
        assert!(a.contains(&"127.0.0.1:8788".to_string()));
        assert!(a.contains(&"http://127.0.0.1:4242".to_string()));
        assert!(!a.iter().any(|s| s.contains("(skin)")));
        // The policy always travels explicitly, and parses back to itself.
        let i = a.iter().position(|s| s == "--frame-ancestors").expect("--frame-ancestors");
        assert_eq!(a[i + 1], k2_core::frame_policy::APP_DEFAULT_SOURCES);
        let mut argv = vec!["k2-daemon".to_string()];
        argv.extend(a.iter().cloned());
        let parsed = parse_args(&argv).expect("argv round-trips");
        assert_eq!(parsed.frame, FramePolicy::app_default());
        assert_eq!(parsed.app, TEST_APP_ID);
    }

    /// S24-8: a helper with no App (or `host`, or junk) refuses to start.
    #[test]
    fn helper_requires_app() {
        let no_app: Vec<String> = [
            "k2-daemon",
            "--skin-gateway",
            "--listen",
            "127.0.0.1:9",
            "--upstream",
            "http://127.0.0.1:8",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let err = parse_args(&no_app).unwrap_err();
        assert!(err.contains("missing --app"), "{err}");
        for bad in ["host", "", "a b", "../x"] {
            let mut argv = no_app.clone();
            argv.push("--app".into());
            argv.push(bad.into());
            let err = parse_args(&argv).unwrap_err();
            assert!(err.contains("--app"), "{bad:?}: {err}");
        }
        let mut inline = no_app.clone();
        inline.push(format!("--app={TEST_APP_ID}"));
        assert_eq!(parse_args(&inline).expect("inline --app").app, TEST_APP_ID);
    }

    const TEST_APP_ID: &str = "0f5e7c1a-3b2d-4e6f-8a9b-1c2d3e4f5a6b";

    fn argv_with(extra: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = [
            "k2-daemon",
            "--skin-gateway",
            "--listen",
            "127.0.0.1:9",
            "--upstream",
            "http://127.0.0.1:8",
            "--app",
            TEST_APP_ID,
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        v.extend(extra.iter().map(|s| s.to_string()));
        v
    }

    #[test]
    fn frame_ancestors_flag_is_validated_and_defaults() {
        assert_eq!(parse_args(&argv_with(&[])).unwrap().frame, FramePolicy::app_default());
        let partner = FramePolicy::from_stored("https://partner.example").unwrap();
        let a = parse_args(&argv_with(&["--frame-ancestors", partner.sources()])).unwrap();
        assert_eq!(a.frame, partner);
        let inline = format!("--frame-ancestors={}", partner.sources());
        assert_eq!(parse_args(&argv_with(&[&inline])).unwrap().frame, partner);
        assert_eq!(
            parse_args(&argv_with(&["--frame-ancestors", "'none'"])).unwrap().frame,
            FramePolicy::deny_all()
        );
        for bad in [
            "*",
            "'self'",
            "'self' tauri://localhost http://tauri.localhost https://*.k2.dev",
            "'self' tauri://localhost http://tauri.localhost https://a.example\r\nX-Evil: 1",
        ] {
            let err = parse_args(&argv_with(&["--frame-ancestors", bad])).unwrap_err();
            assert!(err.contains("--frame-ancestors"), "{bad:?}: {err}");
        }
        let err = parse_args(&argv_with(&["--frame-ancestors"])).unwrap_err();
        assert!(err.contains("source list"), "{err}");
    }

    /// Every framing header line in a reply head.
    fn frame_values(r: &Reply) -> (Vec<String>, Vec<String>) {
        let head = format!("{}\r\n", r.head);
        (
            header_values(&head, "content-security-policy")
                .into_iter()
                .map(str::to_string)
                .collect(),
            header_values(&head, "x-frame-options")
                .into_iter()
                .map(str::to_string)
                .collect(),
        )
    }

    fn assert_framed(r: &Reply, policy: &FramePolicy, what: &str) {
        let (csp, xfo) = frame_values(r);
        assert_eq!(csp, vec![policy.csp_value()], "{what}: exactly one CSP line\n{}", r.head);
        let want_xfo: Vec<String> = policy.xfo_value().map(|v| vec![v.to_string()]).unwrap_or_default();
        assert_eq!(xfo, want_xfo, "{what}: exactly one XFO line\n{}", r.head);
    }

    /// prd-app-frame-ancestors-v1 §5 test 2 + FA20: every helper reply —
    /// pages, files, every error, login/logout cookies, proxied JSON whose
    /// upstream sends its own CSP + XFO — carries exactly this App's
    /// policy. Default, a partner allow-list, and `'none'`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_every_reply_carries_exactly_one_frame_policy() {
        let stub = start_stub().await;
        // A port nothing in this process binds: connects are refused → 502
        // paths. (Not bind(:0)-then-drop: another test could be handed it.)
        let dead = k2_core::test_env::loopback_test_port();
        let root = std::env::temp_dir().join(format!(
            "k2-gw-frame-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).expect("root dir");
        std::fs::write(root.join("index.html"), "<!doctype html><title>root</title>").expect("index");
        std::fs::create_dir_all(root.join("assets")).expect("assets dir");
        std::fs::write(root.join("assets").join("page.html"), "<!doctype html><title>page</title>")
            .expect("page");
        let policies = [
            FramePolicy::app_default(),
            FramePolicy::from_stored("https://partner.example").unwrap(),
            FramePolicy::deny_all(),
        ];
        for policy in &policies {
            let bundled = start_helper_with(stub.port, None, policy).await;
            let rooted = start_helper_with(stub.port, Some(root.clone()), policy).await;
            let down = start_helper_with(dead, None, policy).await;
            let host = format!("Host: {APP}\r\n");
            for (helper, path) in [
                (bundled, "/"),
                (bundled, "/index.html"),
                (bundled, "/login"),
                (bundled, "/reset"),
                (bundled, "/assets/app.js"),
                (rooted, "/"),
                (rooted, "/assets/page.html"),
                (rooted, "/login"),
            ] {
                for method in ["GET", "HEAD"] {
                    let r = send(helper, method, path, &host, "").await;
                    assert_eq!(r.status, 200, "{method} {path}: {}", r.head);
                    assert_framed(&r, policy, &format!("{method} {path}"));
                }
            }
            let cases: Vec<(u16, Reply, &str)> = vec![
                (404, send(rooted, "GET", "/assets/missing.html", &host, "").await, "404 root file"),
                (404, send(bundled, "GET", "/nope", &host, "").await, "404"),
                (401, send(bundled, "GET", "/cli/thread?addr=room", &host, "").await, "401 no cookie"),
                (403, send(bundled, "GET", "/cli/sessions/grid", &host, "").await, "403 never-proxy"),
                (
                    403,
                    send(
                        bundled,
                        "POST",
                        "/cli/thread/post",
                        &format!("{host}Origin: https://evil.example\r\n"),
                        "{}",
                    )
                    .await,
                    "403 cross-origin",
                ),
                (
                    502,
                    send(
                        down,
                        "POST",
                        "/login",
                        &format!("{host}{SAME}"),
                        r#"{"username":"a","password":"b"}"#,
                    )
                    .await,
                    "502 login upstream down",
                ),
                (
                    401,
                    send(down, "POST", "/login", &format!("{host}{SAME}"), "{}").await,
                    "401 empty login",
                ),
            ];
            for (want, r, what) in &cases {
                assert_eq!(r.status, *want, "{what}: {}", r.head);
                assert_framed(r, policy, what);
            }
            // Login and logout (Set-Cookie replies).
            let lr = send(
                bundled,
                "POST",
                "/login",
                &format!("{host}{SAME}"),
                r#"{"username":"stub","password":"not-a-real-password"}"#,
            )
            .await;
            assert_eq!(lr.status, 200, "{}", lr.body);
            assert!(set_cookie_of(&lr).is_some(), "{}", lr.head);
            assert_framed(&lr, policy, "login Set-Cookie");
            let cookie = login(bundled).await;
            // Proxied JSON: the stub (like the daemon) sends its own CSP +
            // XFO; the helper replaces them with this App's policy.
            let pr = send(bundled, "GET", "/cli/thread?addr=room", &format!("{host}{cookie}"), "").await;
            assert_eq!(pr.status, 200, "{}", pr.body);
            assert!(pr.head.contains("X-Stub: yes"), "proxied: {}", pr.head);
            assert_framed(&pr, policy, "proxied JSON");
            let out = send(bundled, "POST", "/logout", &format!("{host}{SAME}{cookie}"), "").await;
            assert_eq!(out.status, 200, "{}", out.body);
            assert_framed(&out, policy, "logout Set-Cookie");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_listen_rejects_non_loopback() {
        let err = parse_args(&[
            "k2-daemon".into(),
            "--skin-gateway".into(),
            "--listen".into(),
            "0.0.0.0:9".into(),
            "--upstream".into(),
            "http://127.0.0.1:8".into(),
            "--app".into(),
            TEST_APP_ID.into(),
        ])
        .unwrap_err();
        assert!(err.contains("loopback"), "{err}");
    }

    #[test]
    fn upload_chunk_body_cap_and_wait_are_route_scoped() {
        let cap = k2_core::fs_guest_upload::MAX_UPLOAD_CHUNK_BODY;
        assert_eq!(request_body_cap("POST", "/cli/fs/upload-chunk"), Some(cap));
        assert_eq!(request_body_cap("post", "/cli/fs/upload-chunk?x=1"), Some(cap));
        // No ceiling anywhere else (each app decides its own sizes).
        assert_eq!(request_body_cap("POST", "/cli/fs/upload-binary"), None);
        assert_eq!(request_body_cap("POST", "/cli/fs/write-file"), None);
        assert_eq!(request_body_cap("GET", "/cli/fs/upload-chunk"), None);
        assert_eq!(request_body_cap("POST", "/cli/skin/profile/image"), Some(crate::app_profile_routes::MAX_BODY));
        assert_eq!(request_body_cap("POST", "/cli/skin/profile"), Some(64 * 1024));
        assert_eq!(request_body_cap("GET", "/cli/skin/profile"), None);
        // A final chunk may fsync a large file: longer upstream wait.
        assert!(upstream_wait("/cli/fs/upload-chunk") >= Duration::from_secs(60));
        assert_eq!(upstream_wait("/cli/thread/post"), Duration::from_secs(10));
    }

    /// One raw POST with a chosen Content-Length; reads until the helper
    /// closes. `body` may be shorter than `claimed`.
    async fn send_claimed(port: u16, target: &str, headers: &str, claimed: usize, body: &[u8]) -> Reply {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.expect("connect helper");
        let head = format!(
            "POST {target} HTTP/1.1\r\n{headers}Content-Type: application/json\r\nContent-Length: {claimed}\r\n\r\n"
        );
        s.write_all(head.as_bytes()).await.expect("write head");
        s.write_all(body).await.expect("write body");
        // Half-close: a body shorter than `claimed` ends here.
        s.shutdown().await.expect("half-close");
        let mut raw = Vec::new();
        tokio::time::timeout(Duration::from_secs(20), s.read_to_end(&mut raw))
            .await
            .expect("helper must answer and close within 20s")
            .expect("read helper");
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (head, body) = text
            .split_once("\r\n\r\n")
            .unwrap_or_else(|| panic!("no HTTP head from helper: {text:?}"));
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .unwrap_or_else(|| panic!("bad status line: {head:?}"));
        Reply { status, head: head.to_string(), body: body.to_string() }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_upload_chunk_proxies_a_chunk_and_413s_a_huge_claim() {
        let stub = start_stub().await;
        let helper = start_helper(stub.port).await;
        let cookie = login(helper).await;
        let headers = format!("Host: {APP}\r\n{cookie}{SAME}");

        // A real-sized chunk (1 MiB of base64) reaches the daemon.
        let chunk = format!(
            r#"{{"workspace":"docs","dir":".","filename":"a.bin","upload_id":"u1","offset":0,"is_last":true,"base64":"{}"}}"#,
            "A".repeat(1024 * 1024)
        );
        let before = stub.seen().len();
        let ok = send_claimed(helper, "/cli/fs/upload-chunk", &headers, chunk.len(), chunk.as_bytes()).await;
        assert_eq!(ok.status, 200, "chunk proxied: {}", ok.body);
        let seen = stub.seen();
        assert_eq!(seen.len(), before + 1, "{seen:?}");
        assert_eq!(seen.last().map(String::as_str), Some("POST /cli/fs/upload-chunk"));

        // A claimed body over one chunk is refused before it is read or
        // allocated, and never reaches the daemon.
        let before = stub.seen();
        let huge = 50usize * 1024 * 1024 * 1024;
        let r = send_claimed(helper, "/cli/fs/upload-chunk", &headers, huge, b"{\"workspace\":").await;
        assert_eq!(r.status, 413, "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).expect("413 JSON");
        assert_eq!(v["error"].as_str(), Some("too_large"), "{}", r.body);
        assert_eq!(stub.seen(), before, "a refused chunk must not reach the upstream");
        // Just over the cap is refused too.
        let over = k2_core::fs_guest_upload::MAX_UPLOAD_CHUNK_BODY + 1;
        let r = send_claimed(helper, "/cli/fs/upload-chunk", &headers, over, b"{").await;
        assert_eq!(r.status, 413, "{}", r.body);
        assert_eq!(stub.seen(), before);
    }

    /// Feedback 39aecf94: a browser's upload POST whose request head
    /// arrives in two reads (a long head split across TCP segments or TLS
    /// records on the way through the tunnel; Firefox sends a long one)
    /// must still reach the daemon with its cookie and its whole body,
    /// never be answered from the first half alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn skin_gateway_upload_with_a_head_split_across_reads_reaches_the_daemon() {
        let stub = start_stub().await;
        let helper = start_helper(stub.port).await;
        let cookie = login(helper).await;
        let body = format!(
            r#"{{"workspace":"docs","dir":".","filename":"a.pdf","base64":"{}"}}"#,
            "QUJD".repeat(4096)
        );
        // Firefox's header order: Content-Length, Origin and Cookie come
        // late in the head, so the first half holds none of them.
        let first = format!(
            "POST /cli/fs/upload-binary HTTP/1.1\r\nHost: {APP}\r\nUser-Agent: Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:133.0) Gecko/20100101 Firefox/133.0\r\nAccept: */*\r\nAccept-Language: en-US,en;q=0.5\r\nAccept-Encoding: gzip, deflate, br, zstd\r\nReferer: https://{APP}/\r\n"
        );
        let second = format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n{SAME}Connection: keep-alive\r\n{cookie}Sec-Fetch-Dest: empty\r\nSec-Fetch-Mode: cors\r\nSec-Fetch-Site: same-origin\r\nPriority: u=0\r\n\r\n",
            body.len()
        );
        let before = stub.seen().len();
        let mut s = TcpStream::connect(("127.0.0.1", helper)).await.expect("connect helper");
        s.write_all(first.as_bytes()).await.expect("write first half");
        s.flush().await.expect("flush");
        tokio::time::sleep(Duration::from_millis(150)).await;
        s.write_all(second.as_bytes()).await.expect("write second half");
        s.write_all(body.as_bytes()).await.expect("write body");
        let mut raw = Vec::new();
        tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut raw))
            .await
            .expect("helper must answer and close within 10s")
            .expect("read helper");
        let text = String::from_utf8_lossy(&raw).into_owned();
        let status = text.split_whitespace().nth(1).unwrap_or("").to_string();
        assert_eq!(status, "200", "a split head must be proxied, not answered from its first half: {text}");
        let seen = stub.seen();
        assert_eq!(seen.len(), before + 1, "the upload reached the daemon once: {seen:?}");
        assert_eq!(seen.last().map(String::as_str), Some("POST /cli/fs/upload-binary"));
    }
}
