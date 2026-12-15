//! S5 viewer/claimer enforcement (prd-presence-multiplayer-v1 §4 + §5.3)
//! — grid-WS gate integration tests.
//!
//! Drives the REAL dispatcher (`k2_daemon::test_harness`) end-to-end,
//! cribbing the S3 kick harness (temp `$HOME`, seeded connect-user
//! sessions, events-WS presence registration) and the S7a pin harness
//! (real `/bin/cat` PTY spawn, grid-WS client, in-process Term reads):
//!
//!   1. (Viewer role removed — prd-remove-viewer-role-v1.md) a Member
//!      grid connection to an agent tab is claimer-CAPABLE at connect, a
//!      Member can't attach to a plain shell the owner opened (the person
//!      floor for shells: 403 shell_tab_needs_admin), and the old
//!      `POST /cli/presence/grant` edit-grant route is gone (405);
//!   4. a MEMBER in viewer MODE (the non-owner default) on an agent tab
//!      is blocked;
//!      flipping `set_mode` to claimer lets input/resize flow; flipping
//!      back re-blocks;
//!   5. an OWNER connection defaults to claimer and is unaffected.
//!
//! Fail-loudly discipline: no unwrap_or-defaults in assertions; every
//! wait has a deadline that panics listing what WAS observed.

use std::sync::Mutex as StdMutex;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

use k2_core::connect_users::{self, Role};
use k2_daemon::test_harness;
use k2_daemon::v2_session_map;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> k2_core::test_env::SerialGuard {
    k2_core::test_env::serial(&TEST_LOCK)
}

const OWNER_TOKEN: &str = "viewer-claimer-owner-token";

type WsClient = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

// ── HTTP + harness helpers (pin_size harness style) ──────────────────

async fn http_post(port: u16, path_and_query: &str, body: &str) -> (String, String) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .expect("connect");
    let req = format!(
        "POST {path_and_query} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).await.expect("write");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.expect("read");
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text
        .lines()
        .next()
        .unwrap_or_else(|| panic!("empty HTTP response: {text:?}"))
        .to_string();
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_else(|| panic!("no header/body split in response: {text:?}"));
    (status, body)
}

/// Redirect `$HOME` to a fresh tempdir and run `f` (kick-suite pattern —
/// the connect-user store lives under `$HOME`). Caller holds `TEST_LOCK`.
fn with_temp_home<F: FnOnce()>(f: F) {
    let prev = std::env::var_os("HOME");
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!("k2-viewer-s5-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&tmp).expect("create temp HOME");
    std::env::set_var("HOME", &tmp);

    f();

    match prev {
        Some(p) => std::env::set_var("HOME", p),
        None => std::env::remove_var("HOME"),
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Seed a connect-user with a role and return a live session token.
fn seed_user_session(username: &str, password: &str, role: Role) -> String {
    connect_users::add_user(username, password).expect("add_user");
    connect_users::set_role(username, role).expect("set_role");
    connect_users::create_session(username)
}

fn futures_block<F: std::future::Future>(fut: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(fut))
}

/// Seed a `projects` row so the session's cwd resolves to a workspace.
fn setup_project(workspace_id: &str) -> std::path::PathBuf {
    let project_path = std::env::temp_dir().join(format!(
        "k2-viewer-s5-test-{}-{}-{}",
        workspace_id,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&project_path);
    std::fs::create_dir_all(&project_path).unwrap();

    let db = k2_core::db::init_for_tests();
    let conn = db.lock();
    conn.execute(
        "INSERT OR REPLACE INTO projects (id, path, name, agent_mode) \
         VALUES (?1, ?2, ?3, 'custom')",
        rusqlite::params![
            workspace_id,
            project_path.to_string_lossy().as_ref(),
            workspace_id,
        ],
    )
    .unwrap();
    project_path
}

/// Spawn a real `/bin/cat` PTY session via the real spawn route.
async fn spawn_cat_session(port: u16, agent_name: &str, cwd: &str) -> String {
    let body = serde_json::json!({
        "agent_name": agent_name,
        "cwd": cwd,
        "command": k2_core::test_env::pty_idle_program("/bin/cat"),
        "cols": 80,
        "rows": 24,
    })
    .to_string();
    let (status, resp) = http_post(
        port,
        &format!("/cli/sessions/v2/spawn?token={OWNER_TOKEN}"),
        &body,
    )
    .await;
    assert!(status.contains("200"), "spawn failed: {status} {resp}");
    let v: serde_json::Value = serde_json::from_str(&resp)
        .unwrap_or_else(|e| panic!("spawn response not JSON ({e}): {resp}"));
    v["sessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("spawn response missing sessionId: {resp}"))
        .to_string()
}

async fn close_session(port: u16, agent_name: &str) {
    let (status, body) = http_post(
        port,
        &format!("/cli/sessions/v2/close?token={OWNER_TOKEN}"),
        &serde_json::json!({ "agent_name": agent_name, "force": true }).to_string(),
    )
    .await;
    assert!(status.contains("200"), "close failed: {status} {body}");
}

/// Spawn an agent tab (`claude`, a test shim that runs `cat`: hold a
/// `k2_core::test_env::AgentShim`) via the real spawn route. A Member may
/// attach to an agent tab; a plain shell someone else opened is refused.
async fn spawn_agent_tab(port: u16, agent_name: &str, cwd: &str) -> String {
    let body = serde_json::json!({
        "agent_name": agent_name,
        "cwd": cwd,
        "command": "claude",
        "cols": 80,
        "rows": 24,
    })
    .to_string();
    let (status, resp) = http_post(
        port,
        &format!("/cli/sessions/v2/spawn?token={OWNER_TOKEN}"),
        &body,
    )
    .await;
    assert!(status.contains("200"), "agent tab spawn failed: {status} {resp}");
    let v: serde_json::Value = serde_json::from_str(&resp)
        .unwrap_or_else(|e| panic!("spawn response not JSON ({e}): {resp}"));
    v["sessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("spawn response missing sessionId: {resp}"))
        .to_string()
}

/// A grid-WS connect with `token` that the daemon refuses: its status and
/// body.
async fn refused_grid_connect(port: u16, session_id: &str, token: &str) -> (u16, String) {
    let url = format!(
        "ws://127.0.0.1:{port}/cli/sessions/grid?session={session_id}&token={token}"
    );
    match tokio_tungstenite::connect_async(&url).await {
        Ok(_) => panic!("grid WS connect to {session_id} was let through"),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => {
            let body = r.body().as_ref().map(|b| String::from_utf8_lossy(b).to_string());
            (r.status().as_u16(), body.unwrap_or_else(|| panic!("a refusal with no body: {r:?}")))
        }
        Err(e) => panic!("grid WS connect to {session_id} failed another way: {e:?}"),
    }
}

/// Connect a grid-WS client with `token` and consume frames until the
/// initial snapshot arrives (the mode ACK follows the snapshot in the
/// initial-state slot, so callers `expect_event(.., "mode", ..)` next).
async fn connect_grid_client(port: u16, session_id: &str, token: &str) -> WsClient {
    let url = format!(
        "ws://127.0.0.1:{port}/cli/sessions/grid?session={session_id}&token={token}"
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("grid WS connect");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("timed out waiting for initial snapshot")
            .expect("WS closed before initial snapshot")
            .expect("WS error before initial snapshot");
        if let Message::Text(text) = msg {
            let v: serde_json::Value = serde_json::from_str(&text).expect("frame JSON");
            if v["event"] == "snapshot" {
                return ws;
            }
        }
    }
}

/// Drain frames until an event named `event` arrives; return its
/// payload. Panics at the deadline listing every event seen.
async fn expect_event(ws: &mut WsClient, event: &str, who: &str) -> serde_json::Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut seen: Vec<String> = Vec::new();
    loop {
        let msg = match tokio::time::timeout_at(deadline, ws.next()).await {
            Ok(Some(Ok(m))) => m,
            Ok(Some(Err(e))) => panic!("{who}: WS error waiting for {event:?}: {e}"),
            Ok(None) => panic!("{who}: WS closed waiting for {event:?}; saw: {seen:?}"),
            Err(_) => panic!(
                "{who}: never saw {event:?} within deadline; saw {} events: {seen:?}",
                seen.len()
            ),
        };
        if let Message::Text(text) = msg {
            let v: serde_json::Value = serde_json::from_str(&text).expect("frame JSON");
            let ev = v["event"].as_str().unwrap_or("").to_string();
            if ev == event {
                return v["payload"].clone();
            }
            seen.push(ev);
        }
    }
}

/// All text currently on the session's Term (scrollback + live grid),
/// read in-process. `/bin/cat`'s PTY runs in canonical mode with ECHO,
/// so any input the daemon actually writes shows up here.
fn grid_text(session_id: &str) -> String {
    let sid = k2_core::session::SessionId::parse(session_id).expect("valid session uuid");
    let session = v2_session_map::lookup_by_session_id(&sid)
        .unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"));
    let tm = session.term();
    let t = tm.lock();
    let snap = k2_core::terminal::snapshot_term("s5-probe", &t, 0);
    let mut out = String::new();
    for row in snap.scrollback.iter().chain(snap.grid.iter()) {
        for run in row {
            out.push_str(&run.text);
        }
        out.push('\n');
    }
    out
}

/// Poll until `needle` shows on the Term; panic loudly at the deadline.
async fn assert_text_appears(session_id: &str, needle: &str, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if grid_text(session_id).contains(needle) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: {needle:?} never appeared on the Term; grid was:\n{}",
            grid_text(session_id)
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Outwait the write/echo path, then assert `needle` is ABSENT.
async fn assert_text_never_appears(session_id: &str, needle: &str, what: &str) {
    tokio::time::sleep(Duration::from_millis(500)).await;
    let text = grid_text(session_id);
    assert!(
        !text.contains(needle),
        "{what}: {needle:?} reached the PTY (must have been dropped); grid:\n{text}"
    );
}

/// Current live Term dims for a session, read in-process.
fn live_dims(session_id: &str) -> (u16, u16) {
    use k2_core::terminal::Dimensions;
    let sid = k2_core::session::SessionId::parse(session_id).expect("valid session uuid");
    let session = v2_session_map::lookup_by_session_id(&sid)
        .unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"));
    let tm = session.term();
    let t = tm.lock();
    (t.columns() as u16, t.screen_lines() as u16)
}

/// Poll until the live dims equal `want`; panic loudly otherwise.
async fn assert_dims_settle(session_id: &str, want: (u16, u16), what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let mut got = live_dims(session_id);
    while got != want && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(15)).await;
        got = live_dims(session_id);
    }
    assert_eq!(got, want, "{what}: dims never settled to {want:?} (last {got:?})");
}

async fn send_json(ws: &mut WsClient, value: serde_json::Value, what: &str) {
    ws.send(Message::Text(value.to_string().into()))
        .await
        .unwrap_or_else(|e| panic!("{what}: send failed: {e}"));
}

// ─────────────────────────────────────────────────────────────────────
// 1 — Viewer role removed: a Member grid connection is claimer-CAPABLE
//     at connect (only the per-window MODE gates it), and the Viewer
//     edit-grant route is gone.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_connection_is_capable_and_grant_route_is_gone() {
    let _g = lock();
    with_temp_home(|| {
        let member_tok = seed_user_session("s5_capable", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));
        let ws_id = format!("s5-capable-ws-{}", std::process::id());
        let project_path = setup_project(&ws_id);

        // The owner's plain shell: a Member can't attach to it. (Before the
        // agent shims: while they're set, only shimmed programs start.)
        futures_block(async {
            let shell = "tab-s5-owner-shell";
            let shell_id =
                spawn_cat_session(d.port, shell, &project_path.to_string_lossy()).await;
            let (status, body) = refused_grid_connect(d.port, &shell_id, &member_tok).await;
            assert_eq!(status, 403, "a Member on the owner's shell: {body}");
            assert!(body.contains("\"code\":\"shell_tab_needs_admin\""), "{body}");
            close_session(d.port, shell).await;
        });

        let _shim = k2_core::test_env::AgentShim::install();
        futures_block(async {
            let agent = "tab-s5-capable";
            let session_id =
                spawn_agent_tab(d.port, agent, &project_path.to_string_lossy()).await;

            let mut grid = connect_grid_client(d.port, &session_id, &member_tok).await;
            // Non-owner default MODE is still viewer (the eye), but every
            // login is CAPABLE — there is no ungranted Viewer any more.
            let mode = expect_event(&mut grid, "mode", "member connect").await;
            assert_eq!(mode["mode"], "viewer", "connect ACK: {mode}");
            assert_eq!(mode["capable"], true, "connect ACK: {mode}");

            // The Viewer edit-grant route is gone: POST is not allowed.
            let (status, body) = http_post(
                d.port,
                &format!("/cli/presence/grant?token={OWNER_TOKEN}"),
                &serde_json::json!({ "username": "s5_capable", "granted": true }).to_string(),
            )
            .await;
            assert!(status.contains("405"), "presence/grant must be gone: {status} {body}");

            close_session(d.port, agent).await;
        });
    });
}

// ─────────────────────────────────────────────────────────────────────
// 4 — member: viewer MODE blocks a capable user; set_mode flips it
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_blocked_in_viewer_mode_flows_after_claimer_flip() {
    let _g = lock();
    with_temp_home(|| {
        let _shim = k2_core::test_env::AgentShim::install();
        let member_tok = seed_user_session("s5_member", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        futures_block(async {
            let ws_id = format!("s5-member-ws-{}", std::process::id());
            let project_path = setup_project(&ws_id);
            let agent = "tab-s5-member";
            let session_id =
                spawn_agent_tab(d.port, agent, &project_path.to_string_lossy()).await;

            let mut grid = connect_grid_client(d.port, &session_id, &member_tok).await;

            // Non-owner default mode is viewer — but a member IS capable.
            let mode = expect_event(&mut grid, "mode", "member connect").await;
            assert_eq!(mode["mode"], "viewer", "connect ACK: {mode}");
            assert_eq!(mode["capable"], true, "connect ACK: {mode}");

            // Viewer MODE blocks even a capable role (mode AND capability).
            send_json(
                &mut grid,
                serde_json::json!({ "action": "input", "text": "S5_MEMBER_HIDDEN\r" }),
                "member viewer-mode input",
            )
            .await;
            let denied =
                expect_event(&mut grid, "input_denied", "member viewer-mode").await;
            assert_eq!(denied["reason"], "viewer", "payload: {denied}");
            assert_text_never_appears(
                &session_id,
                "S5_MEMBER_HIDDEN",
                "member viewer-mode input",
            )
            .await;

            // Flip to claimer → flows.
            send_json(
                &mut grid,
                serde_json::json!({ "action": "set_mode", "mode": "claimer" }),
                "member set_mode claimer",
            )
            .await;
            let mode = expect_event(&mut grid, "mode", "member set_mode").await;
            assert_eq!(mode["mode"], "claimer", "ACK: {mode}");
            assert_eq!(mode["capable"], true, "ACK: {mode}");
            send_json(
                &mut grid,
                serde_json::json!({ "action": "input", "text": "S5_MEMBER_SHOWN\r" }),
                "member claimer input",
            )
            .await;
            assert_text_appears(&session_id, "S5_MEMBER_SHOWN", "member claimer input")
                .await;
            send_json(
                &mut grid,
                serde_json::json!({ "action": "resize", "cols": 120, "rows": 36 }),
                "member claimer resize",
            )
            .await;
            assert_dims_settle(&session_id, (120, 36), "member claimer resize").await;

            // Flip back to viewer → blocked again.
            send_json(
                &mut grid,
                serde_json::json!({ "action": "set_mode", "mode": "viewer" }),
                "member set_mode viewer",
            )
            .await;
            let mode = expect_event(&mut grid, "mode", "member set_mode viewer").await;
            assert_eq!(mode["mode"], "viewer", "ACK: {mode}");
            assert_eq!(mode["capable"], true, "ACK: {mode}");
            send_json(
                &mut grid,
                serde_json::json!({ "action": "input", "text": "S5_MEMBER_AGAIN\r" }),
                "member re-blocked input",
            )
            .await;
            assert_text_never_appears(
                &session_id,
                "S5_MEMBER_AGAIN",
                "member re-blocked input",
            )
            .await;

            close_session(d.port, agent).await;
        });
    });
}

// ─────────────────────────────────────────────────────────────────────
// 5 — owner: default claimer, completely unaffected by S5
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_defaults_to_claimer_and_is_unaffected() {
    let _g = lock();
    with_temp_home(|| {
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        futures_block(async {
            let ws_id = format!("s5-owner-ws-{}", std::process::id());
            let project_path = setup_project(&ws_id);
            let agent = "tab-s5-owner";
            let session_id =
                spawn_cat_session(d.port, agent, &project_path.to_string_lossy()).await;

            let mut grid = connect_grid_client(d.port, &session_id, OWNER_TOKEN).await;

            // Owner default: claimer + capable, straight from connect.
            let mode = expect_event(&mut grid, "mode", "owner connect").await;
            assert_eq!(mode["mode"], "claimer", "connect ACK: {mode}");
            assert_eq!(mode["capable"], true, "connect ACK: {mode}");

            // Input + resize flow with no set_mode ever sent (an older
            // client's behavior is byte-identical to pre-S5).
            send_json(
                &mut grid,
                serde_json::json!({ "action": "input", "text": "S5_OWNER_TYPES\r" }),
                "owner input",
            )
            .await;
            assert_text_appears(&session_id, "S5_OWNER_TYPES", "owner input").await;
            send_json(
                &mut grid,
                serde_json::json!({ "action": "resize", "cols": 132, "rows": 43 }),
                "owner resize",
            )
            .await;
            assert_dims_settle(&session_id, (132, 43), "owner resize").await;

            close_session(d.port, agent).await;
        });
    });
}

// ─────────────────────────────────────────────────────────────────────
// 6 — stream token: default claimer (prd-v1-api-completion §3 flip)
// ─────────────────────────────────────────────────────────────────────

/// A STREAM-TOKEN connection (the `/v1` API caller's per-session bearer)
/// now defaults to CLAIMER mode — the token is a deliberate, per-session,
/// single-purpose credential minted so a machine client can DRIVE exactly
/// this session, so the 0.40.27 viewer-default `set_mode` handshake is
/// gone: input flows straight from connect. `set_mode viewer` still works
/// for a read-only watcher, and the token stays scoped to ITS session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stream_token_defaults_to_claimer() {
    let _g = lock();
    with_temp_home(|| {
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        futures_block(async {
            let ws_id = format!("s5-streamtok-ws-{}", std::process::id());
            let project_path = setup_project(&ws_id);
            let agent = "tab-s5-streamtok";
            let session_id =
                spawn_cat_session(d.port, agent, &project_path.to_string_lossy()).await;

            // Mint the per-session stream token exactly as the /v1 spawn
            // routes do, and connect the grid WS with it.
            let sid = k2_core::session::SessionId::parse(&session_id).expect("uuid");
            let stream_tok = k2_daemon::stream_token::mint(&sid);
            let mut grid = connect_grid_client(d.port, &session_id, &stream_tok).await;

            // Connect-time mode ACK: claimer + capable, NO handshake needed.
            let mode = expect_event(&mut grid, "mode", "stream-token connect").await;
            assert_eq!(
                mode["mode"], "claimer",
                "stream tokens default to claimer (PRD §3 flip): {mode}"
            );
            assert_eq!(mode["capable"], true, "connect ACK: {mode}");

            // Input flows immediately — the whole point of the flip.
            send_json(
                &mut grid,
                serde_json::json!({ "action": "input", "text": "S5_STREAM_DRIVES\r" }),
                "stream-token input",
            )
            .await;
            assert_text_appears(&session_id, "S5_STREAM_DRIVES", "stream-token input").await;

            // Opting DOWN to viewer still works and blocks input.
            send_json(
                &mut grid,
                serde_json::json!({ "action": "set_mode", "mode": "viewer" }),
                "stream-token set_mode viewer",
            )
            .await;
            let mode = expect_event(&mut grid, "mode", "stream-token viewer ACK").await;
            assert_eq!(mode["mode"], "viewer", "ACK: {mode}");
            send_json(
                &mut grid,
                serde_json::json!({ "action": "input", "text": "S5_STREAM_BLOCKED\r" }),
                "stream-token viewer input",
            )
            .await;
            assert_text_never_appears(&session_id, "S5_STREAM_BLOCKED", "viewer-mode stream token")
                .await;

            close_session(d.port, agent).await;
        });
    });
}

// ─────────────────────────────────────────────────────────────────────
// 7 — OSC 52 copies over the real grid socket: only the claimer gets
//     one, and never on a login that was revoked meanwhile
// ─────────────────────────────────────────────────────────────────────

/// The program in `session_id` copies `text` (an OSC 52 store parsed into
/// its Term in-process, the way its IO thread does).
fn program_copies(session_id: &str, text: &str) {
    use base64::Engine as _;
    let sid = k2_core::session::SessionId::parse(session_id).expect("valid session uuid");
    let session = v2_session_map::lookup_by_session_id(&sid)
        .unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"));
    let b64 = base64::engine::general_purpose::STANDARD.encode(text);
    let tm = session.term();
    let mut t = tm.lock();
    let mut parser: vte::ansi::Processor = vte::ansi::Processor::new();
    parser.advance(&mut *t, format!("\x1b]52;c;{b64}\x07").as_bytes());
}

/// The session's active subscriber id (0 = unclaimed).
fn active_subscriber(session_id: &str) -> u64 {
    let sid = k2_core::session::SessionId::parse(session_id).expect("valid session uuid");
    v2_session_map::lookup_by_session_id(&sid)
        .unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"))
        .active_subscriber
        .load(std::sync::atomic::Ordering::SeqCst)
}

/// Poll until the active subscriber is nonzero and not `other`.
async fn wait_claimed_away_from(session_id: &str, other: u64, what: &str) -> u64 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let a = active_subscriber(session_id);
        if a != 0 && a != other {
            return a;
        }
        assert!(tokio::time::Instant::now() < deadline, "{what}: the claim never moved (active {a})");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

/// Read frames for a while; panic on any `clipboard` frame.
async fn expect_no_clipboard(ws: &mut WsClient, who: &str) {
    let until = tokio::time::Instant::now() + Duration::from_millis(700);
    loop {
        match tokio::time::timeout_at(until, ws.next()).await {
            Err(_) => return,
            Ok(Some(Ok(Message::Text(text)))) => {
                let v: serde_json::Value = serde_json::from_str(&text).expect("frame JSON");
                assert_ne!(v["event"], "clipboard", "{who}: got a clipboard frame: {}", v["payload"]);
            }
            Ok(Some(Ok(_))) => {}
            Ok(Some(Err(e))) => panic!("{who}: WS error: {e}"),
            Ok(None) => panic!("{who}: WS closed"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clipboard_goes_to_the_claimer_only_and_never_past_a_revoked_login() {
    let _g = lock();
    with_temp_home(|| {
        let _shim = k2_core::test_env::AgentShim::install();
        let member_tok = seed_user_session("s5_clip", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        futures_block(async {
            let ws_id = format!("s5-clip-ws-{}", std::process::id());
            let project_path = setup_project(&ws_id);
            let agent = "tab-s5-clip";
            let session_id =
                spawn_agent_tab(d.port, agent, &project_path.to_string_lossy()).await;

            let mut owner = connect_grid_client(d.port, &session_id, OWNER_TOKEN).await;
            expect_event(&mut owner, "mode", "owner connect").await;
            let mut member = connect_grid_client(d.port, &session_id, &member_tok).await;
            expect_event(&mut member, "mode", "member connect").await;

            // Two viewers, nobody claimed: the copy goes nowhere.
            assert_eq!(active_subscriber(&session_id), 0, "nobody has claimed yet");
            program_copies(&session_id, "unclaimed-copy");
            expect_no_clipboard(&mut owner, "owner, unclaimed").await;
            expect_no_clipboard(&mut member, "member, unclaimed").await;

            // The owner claims: only the owner gets the copy.
            send_json(
                &mut owner,
                serde_json::json!({ "action": "set_active", "active": true, "cols": 80, "rows": 24 }),
                "owner claim",
            )
            .await;
            let owner_id = wait_claimed_away_from(&session_id, 0, "owner claim").await;
            program_copies(&session_id, "owner-copy");
            let p = expect_event(&mut owner, "clipboard", "owner, claimed").await;
            assert_eq!(p["text"], "owner-copy", "payload: {p}");
            expect_no_clipboard(&mut member, "member, owner claimed").await;

            // The member takes over by typing: the copy follows, to the
            // member only.
            send_json(&mut member, serde_json::json!({ "action": "set_mode", "mode": "claimer" }), "member set_mode").await;
            expect_event(&mut member, "mode", "member set_mode").await;
            send_json(&mut member, serde_json::json!({ "action": "input", "text": "x" }), "member types").await;
            wait_claimed_away_from(&session_id, owner_id, "member takeover").await;
            program_copies(&session_id, "member-copy");
            let p = expect_event(&mut member, "clipboard", "member, claimed").await;
            assert_eq!(p["text"], "member-copy", "payload: {p}");
            expect_no_clipboard(&mut owner, "owner, member claimed").await;

            // The member's login is revoked (the account stays) and it sends
            // nothing more: the next copy is not delivered and the socket
            // closes as revoked.
            connect_users::revoke_user_sessions("s5_clip");
            program_copies(&session_id, "after-revoke");
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                match tokio::time::timeout_at(deadline, member.next()).await {
                    Err(_) => panic!("the revoked member's socket stayed open"),
                    Ok(Some(Ok(Message::Text(text)))) => {
                        let v: serde_json::Value = serde_json::from_str(&text).expect("frame JSON");
                        assert_ne!(v["event"], "clipboard", "a copy reached a revoked login: {}", v["payload"]);
                    }
                    Ok(Some(Ok(Message::Close(frame)))) => {
                        let code = frame.map(|f| u16::from(f.code));
                        assert_eq!(code, Some(k2_daemon::presence::WS_CLOSE_SESSION_REVOKED), "close code");
                        break;
                    }
                    Ok(Some(Ok(_))) => {}
                    Ok(Some(Err(e))) => panic!("member WS error before the close: {e}"),
                    Ok(None) => panic!("member WS ended without a close frame"),
                }
            }
            expect_no_clipboard(&mut owner, "owner, after the revoke").await;

            close_session(d.port, agent).await;
        });
    });
}

// ─────────────────────────────────────────────────────────────────────
// 8 — viewer refresh (`resync`, plan-kessel-polish-windows-redraw-v2
//     §B.1): a Member in viewer MODE may refresh its own picture; a
//     refresh that was queued before the login went away never reads
//     the screen for it; and a refresh sent after removal closes the
//     socket with no picture.
// ─────────────────────────────────────────────────────────────────────

/// Read until the socket closes. Panics on a grid picture first, on a
/// transport error, or on a close with any code but `code`.
async fn expect_close_without_picture(grid: &mut WsClient, code: u16, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, grid.next()).await {
            Err(_) => panic!("{what}: the socket stayed open"),
            Ok(None) => panic!("{what}: the socket ended with no close frame"),
            Ok(Some(Err(e))) => panic!("{what}: transport error instead of a close: {e}"),
            Ok(Some(Ok(Message::Close(frame)))) => {
                let frame = frame.unwrap_or_else(|| panic!("{what}: a close with no code"));
                assert_eq!(u16::from(frame.code), code, "{what}: close {frame:?}");
                return;
            }
            Ok(Some(Ok(Message::Text(text)))) => {
                let v: serde_json::Value = serde_json::from_str(&text).expect("frame JSON");
                assert_ne!(v["event"], "snapshot", "{what}: got a picture: {text}");
            }
            Ok(Some(Ok(Message::Binary(_)))) => panic!("{what}: got a binary grid frame"),
            Ok(Some(Ok(_))) => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_viewer_may_resync_until_the_login_is_removed() {
    let _g = lock();
    with_temp_home(|| {
        let _shim = k2_core::test_env::AgentShim::install();
        let member_tok = seed_user_session("s5_resync", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        futures_block(async {
            let ws_id = format!("s5-resync-ws-{}", std::process::id());
            let project_path = setup_project(&ws_id);
            let agent = "tab-s5-resync";
            let session_id =
                spawn_agent_tab(d.port, agent, &project_path.to_string_lossy()).await;

            let mut grid = connect_grid_client(d.port, &session_id, &member_tok).await;
            let mode = expect_event(&mut grid, "mode", "member connect").await;
            assert_eq!(mode["mode"], "viewer", "connect ACK: {mode}");

            // View-only, and still allowed to refresh its own picture.
            send_json(&mut grid, serde_json::json!({ "action": "resync" }), "member resync").await;
            let snap = expect_event(&mut grid, "snapshot", "member viewer resync").await;
            assert!(snap["version"].is_u64(), "a full frame: {snap}");

            // The login goes away: the next client frame is refused and
            // the socket closes (access lost), with no picture first.
            k2_core::connect_users::remove_user("s5_resync").expect("remove login");
            send_json(&mut grid, serde_json::json!({ "action": "resync" }), "revoked resync").await;
            expect_close_without_picture(&mut grid, 4013, "resync after removal").await;

            close_session(d.port, agent).await;
        });
    });
}

/// A refresh queued inside the pacing interval, then the login removed
/// while it waits (no further client frame): the deferred refresh asks
/// again before reading the screen, and closes the socket (revoked)
/// instead of sending a picture.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_resync_reads_nothing_after_the_login_is_removed() {
    let _g = lock();
    with_temp_home(|| {
        let _shim = k2_core::test_env::AgentShim::install();
        let member_tok = seed_user_session("s5_resync_q", "password123", Role::Member);
        let d = futures_block(test_harness::start(OWNER_TOKEN));

        futures_block(async {
            let ws_id = format!("s5-resync-q-ws-{}", std::process::id());
            let project_path = setup_project(&ws_id);
            let agent = "tab-s5-resync-q";
            let session_id =
                spawn_agent_tab(d.port, agent, &project_path.to_string_lossy()).await;

            let mut grid = connect_grid_client(d.port, &session_id, &member_tok).await;
            let mode = expect_event(&mut grid, "mode", "member connect").await;
            assert_eq!(mode["mode"], "viewer", "connect ACK: {mode}");

            // First refresh: served at once, starting the 250 ms pacing.
            send_json(&mut grid, serde_json::json!({ "action": "resync" }), "first resync").await;
            expect_event(&mut grid, "snapshot", "first resync").await;
            // Second refresh: queued behind the pacing. The mode ACK that
            // follows is the enqueue barrier: frames are handled in order,
            // so once it arrives the refresh is queued.
            send_json(&mut grid, serde_json::json!({ "action": "resync" }), "queued resync").await;
            send_json(&mut grid, serde_json::json!({ "action": "set_mode", "mode": "viewer" }), "barrier")
                .await;
            let ack = expect_event(&mut grid, "mode", "enqueue barrier").await;
            assert_eq!(ack["mode"], "viewer", "barrier ACK: {ack}");

            // Removed while it waits; no further client frame is sent.
            k2_core::connect_users::remove_user("s5_resync_q").expect("remove login");
            expect_close_without_picture(&mut grid, 4003, "queued resync after removal").await;

            close_session(d.port, agent).await;
        });
    });
}
