//! `Inbound::Resync` — a viewer refreshes its picture on the live grid
//! socket (plan-kessel-polish-windows-redraw-v2 §B.1, R1).
//!
//! Real PTY sessions (`/bin/cat`) through the real spawn route, real
//! grid-WS clients through the real dispatcher. What these pin:
//!
//!   - a refresh answers with ONE full frame in the connection's own
//!     encoding (JSON text or the k1 binary wire), at or after the
//!     version the viewer already has, and no other viewer (JSON or k1)
//!     sees anything;
//!   - a flood of requests coalesces into at most two refreshes;
//!   - a view-only window may refresh, and a refresh writes nothing to
//!     the program, resizes nothing, claims nothing and bumps no
//!     generation;
//!   - under heavy output, with the k1 viewer's acks paused, a refresh
//!     is the one frame that gets through, restamps the floor (nothing
//!     at or below it follows) and restarts the ack pacing.
//!
//! Fail-loudly discipline: every wait has a deadline that panics with
//! what was received.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

use k2_core::terminal::grid_wire;
use k2_daemon::test_harness;
use k2_daemon::v2_session_map;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

/// This binary's lock, under a stub `$HOME` (never the real one). The
/// env lock first, then the module lock (`k2_core::test_env::serial`'s
/// order).
fn lock() -> (k2_core::test_env::StubHome, k2_core::test_env::SerialGuard) {
    let home = k2_core::test_env::StubHome::new("grid-resync");
    (home, k2_core::test_env::serial(&TEST_LOCK))
}

const OWNER_TOKEN: &str = "grid-resync-owner-token";

/// Pacing floor between two refreshes on one connection (mirrors
/// `RESYNC_MIN_INTERVAL_MS` in `sessions_grid_ws`).
const RESYNC_MIN_INTERVAL: Duration = Duration::from_millis(250);

type WsClient = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
>;

async fn http_post(port: u16, path_and_query: &str, body: &str) -> String {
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
    text.split_once("\r\n\r\n")
        .map(|(_, b)| b.to_string())
        .unwrap_or_else(|| panic!("no header/body split in response: {text:?}"))
}

async fn spawn_cat_session(port: u16, agent_name: &str) -> String {
    let body = serde_json::json!({
        "agent_name": agent_name,
        "cwd": std::env::temp_dir().to_string_lossy(),
        "command": k2_core::test_env::pty_idle_program("/bin/cat"),
        "cols": 80,
        "rows": 24,
    })
    .to_string();
    let resp = http_post(
        port,
        &format!("/cli/sessions/v2/spawn?token={OWNER_TOKEN}"),
        &body,
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&resp)
        .unwrap_or_else(|e| panic!("spawn response not JSON ({e}): {resp}"));
    v["sessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("spawn response missing sessionId: {resp}"))
        .to_string()
}

/// Teardown: force-close the session so the cat child is reaped.
async fn close_session(port: u16, session_id: &str) {
    let _ = http_post(
        port,
        &format!("/cli/sessions/v2/close?token={OWNER_TOKEN}"),
        &serde_json::json!({ "session_id": session_id, "force": true }).to_string(),
    )
    .await;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Snapshot,
    Delta,
}

/// One grid frame as a client sees it, either encoding.
#[derive(Debug, Clone)]
struct Grid {
    kind: Kind,
    version: u64,
    /// `true` = arrived as a k1 binary message, `false` = JSON text.
    binary: bool,
    /// Every row's text in the frame (for content checks).
    text: String,
    /// The decoded frame, either encoding.
    payload: Payload,
}

#[derive(Debug, Clone)]
enum Payload {
    Snapshot(k2_core::terminal::TermGridSnapshot),
    Delta(k2_core::terminal::TermGridDelta),
}

fn runs_text(rows: &[Vec<k2_core::terminal::CellRun>]) -> String {
    let mut out = String::new();
    for row in rows {
        for run in row {
            out.push_str(&run.text);
        }
        out.push('\n');
    }
    out
}

/// Decode a WS message into a grid frame; `None` for every other event
/// (label, mode, pin, title, ping, ...).
fn as_grid(msg: &Message) -> Option<Grid> {
    match msg {
        Message::Binary(bytes) => match grid_wire::decode_frame(bytes) {
            Ok(grid_wire::WireFrame::Snapshot(s)) => Some(Grid {
                kind: Kind::Snapshot,
                version: s.version,
                binary: true,
                text: format!("{}{}", runs_text(&s.scrollback), runs_text(&s.grid)),
                payload: Payload::Snapshot(s),
            }),
            Ok(grid_wire::WireFrame::Delta(d)) => {
                let damaged: Vec<Vec<k2_core::terminal::CellRun>> =
                    d.damaged_rows.iter().map(|r| r.runs.clone()).collect();
                Some(Grid {
                    kind: Kind::Delta,
                    version: d.version,
                    binary: true,
                    text: format!("{}{}", runs_text(&d.scrollback_appended), runs_text(&damaged)),
                    payload: Payload::Delta(d),
                })
            }
            Err(e) => panic!("k1 frame failed to decode: {e:?}"),
        },
        Message::Text(text) => {
            let v: serde_json::Value = serde_json::from_str(text)
                .unwrap_or_else(|e| panic!("text frame is not JSON ({e}): {text}"));
            let (kind, payload) = match v["event"].as_str() {
                Some("snapshot") => (
                    Kind::Snapshot,
                    Payload::Snapshot(
                        serde_json::from_value(v["payload"].clone())
                            .unwrap_or_else(|e| panic!("snapshot payload ({e}): {text}")),
                    ),
                ),
                Some("delta") => (
                    Kind::Delta,
                    Payload::Delta(
                        serde_json::from_value(v["payload"].clone())
                            .unwrap_or_else(|e| panic!("delta payload ({e}): {text}")),
                    ),
                ),
                _ => return None,
            };
            let version = v["payload"]["version"]
                .as_u64()
                .unwrap_or_else(|| panic!("grid frame without a version: {text}"));
            Some(Grid { kind, version, binary: false, text: text.to_string(), payload })
        }
        _ => None,
    }
}

/// Connect a grid client (`k1` = `&proto=k1`) and return it with its
/// initial snapshot.
async fn connect(port: u16, session_id: &str, k1: bool) -> (WsClient, Grid) {
    let proto = if k1 { "&proto=k1" } else { "" };
    let url = format!(
        "ws://127.0.0.1:{port}/cli/sessions/grid?session={session_id}&token={OWNER_TOKEN}{proto}"
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .expect("grid WS connect");
    let first = next_grid(&mut ws, Duration::from_secs(10), "initial snapshot")
        .await
        .expect("no initial snapshot");
    assert_eq!(first.kind, Kind::Snapshot, "the first grid frame is the attach snapshot");
    assert_eq!(first.binary, k1, "attach snapshot in the negotiated encoding");
    (ws, first)
}

/// The next grid frame within `wait`, or `None` if none came. Panics if
/// the socket closes or errors.
async fn next_grid(ws: &mut WsClient, wait: Duration, what: &str) -> Option<Grid> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        match tokio::time::timeout_at(deadline, ws.next()).await {
            Err(_) => return None,
            Ok(None) => panic!("{what}: WS closed"),
            Ok(Some(Err(e))) => panic!("{what}: WS error: {e}"),
            Ok(Some(Ok(m))) => {
                if let Some(g) = as_grid(&m) {
                    return Some(g);
                }
            }
        }
    }
}

/// Every grid frame that arrives within `wait`.
async fn grids_within(ws: &mut WsClient, wait: Duration, what: &str) -> Vec<Grid> {
    let deadline = tokio::time::Instant::now() + wait;
    let mut out = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return out;
        }
        match next_grid(ws, left, what).await {
            Some(g) => out.push(g),
            None => return out,
        }
    }
}

/// Drain until `needle` shows in a grid frame; returns the highest
/// version seen. Panics at the deadline.
async fn wait_for_text(ws: &mut WsClient, needle: &str, what: &str) -> u64 {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut seen = 0usize;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        let g = next_grid(ws, left, what)
            .await
            .unwrap_or_else(|| panic!("{what}: never saw {needle:?} ({seen} grid frames)"));
        seen += 1;
        if g.text.contains(needle) {
            return g.version;
        }
    }
}

/// Drain frames until the socket has been quiet for `quiet`; returns the
/// highest version seen (or `floor` when none came).
async fn settle(ws: &mut WsClient, floor: u64, quiet: Duration, what: &str) -> u64 {
    let mut top = floor;
    while let Some(g) = next_grid(ws, quiet, what).await {
        top = top.max(g.version);
    }
    top
}

async fn send(ws: &mut WsClient, value: serde_json::Value, what: &str) {
    ws.send(Message::Text(value.to_string()))
        .await
        .unwrap_or_else(|e| panic!("{what}: send failed: {e}"));
}

async fn resync(ws: &mut WsClient, what: &str) {
    send(ws, serde_json::json!({ "action": "resync" }), what).await;
}

/// Text on the session's Term (scrollback + grid), read in-process.
fn term_text(session_id: &str) -> String {
    let sid = k2_core::session::SessionId::parse(session_id).expect("session uuid");
    let session = v2_session_map::lookup_by_session_id(&sid)
        .unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"));
    let tm = session.term();
    let t = tm.lock();
    let snap = k2_core::terminal::snapshot_term("resync-probe", &t, 0);
    format!("{}{}", runs_text(&snap.scrollback), runs_text(&snap.grid))
}

/// (active subscriber, resize generation, cols, rows), read in-process.
fn session_state(session_id: &str) -> (u64, u64, usize, usize) {
    use k2_core::terminal::Dimensions;
    let sid = k2_core::session::SessionId::parse(session_id).expect("session uuid");
    let session = v2_session_map::lookup_by_session_id(&sid)
        .unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"));
    let active = session.active_subscriber.load(Ordering::SeqCst);
    let gen = session.resize_generation();
    let tm = session.term();
    let t = tm.lock();
    (active, gen, t.columns(), t.screen_lines())
}

/// A refresh answers with one full frame in the asker's encoding, at or
/// after what it already had; the other viewer (the other encoding)
/// sees nothing. Both ways round, so JSON and k1 are each the asker
/// once.
#[tokio::test(flavor = "multi_thread")]
async fn resync_answers_one_full_frame_in_each_connections_encoding() {
    let _g = lock();
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let session_id = spawn_cat_session(daemon.port, "grid-resync-encodings").await;

    let (mut json, json_first) = connect(daemon.port, &session_id, false).await;
    let (mut k1, k1_first) = connect(daemon.port, &session_id, true).await;

    let marker = "resync-marker-q4z";
    send(&mut json, serde_json::json!({ "action": "input", "text": format!("{marker}\r") }), "type")
        .await;
    let json_top = wait_for_text(&mut json, marker, "json viewer").await;
    let k1_top = wait_for_text(&mut k1, marker, "k1 viewer").await;
    let json_top = settle(&mut json, json_top.max(json_first.version), Duration::from_millis(400), "json settle").await;
    let k1_top = settle(&mut k1, k1_top.max(k1_first.version), Duration::from_millis(400), "k1 settle").await;

    // JSON viewer asks.
    resync(&mut json, "json resync").await;
    let snap = next_grid(&mut json, Duration::from_secs(5), "json resync")
        .await
        .expect("json viewer: no frame answered its resync");
    assert_eq!(snap.kind, Kind::Snapshot, "resync answers with a FULL frame: {snap:?}");
    assert!(!snap.binary, "JSON connection gets JSON text");
    assert!(snap.text.contains(marker), "the refresh carries the current screen");
    assert!(snap.version >= json_top, "never behind what the viewer had ({} < {json_top})", snap.version);
    let leaked = grids_within(&mut k1, Duration::from_millis(500), "k1 bystander").await;
    assert!(leaked.is_empty(), "the other viewer must see nothing: {leaked:?}");

    // k1 viewer asks.
    resync(&mut k1, "k1 resync").await;
    let snap = next_grid(&mut k1, Duration::from_secs(5), "k1 resync")
        .await
        .expect("k1 viewer: no frame answered its resync");
    assert_eq!(snap.kind, Kind::Snapshot, "resync answers with a FULL frame: {snap:?}");
    assert!(snap.binary, "k1 connection gets the binary wire");
    assert!(snap.text.contains(marker), "the refresh carries the current screen");
    assert!(snap.version >= k1_top, "never behind what the viewer had ({} < {k1_top})", snap.version);
    let leaked = grids_within(&mut json, Duration::from_millis(500), "json bystander").await;
    assert!(leaked.is_empty(), "the other viewer must see nothing: {leaked:?}");

    close_session(daemon.port, &session_id).await;
}

/// A burst of requests costs at most two refreshes (the first, then one
/// for everything that arrived after it), and the gate is not wedged
/// afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_resync_flood_coalesces() {
    let _g = lock();
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let session_id = spawn_cat_session(daemon.port, "grid-resync-flood").await;
    let (mut ws, first) = connect(daemon.port, &session_id, false).await;
    settle(&mut ws, first.version, Duration::from_millis(500), "pre-flood settle").await;

    for _ in 0..60 {
        resync(&mut ws, "flood").await;
    }
    let got = grids_within(&mut ws, RESYNC_MIN_INTERVAL * 6, "flood").await;
    assert!(
        got.iter().all(|g| g.kind == Kind::Snapshot),
        "a quiet pane's only frames are refreshes: {got:?}"
    );
    assert!(
        (1..=2).contains(&got.len()),
        "60 requests must coalesce into one or two refreshes, got {}",
        got.len()
    );

    // Not wedged: a later request is answered.
    resync(&mut ws, "after flood").await;
    let snap = next_grid(&mut ws, Duration::from_secs(5), "after flood")
        .await
        .expect("a request after the flood went unanswered");
    assert_eq!(snap.kind, Kind::Snapshot);

    close_session(daemon.port, &session_id).await;
}

/// A view-only window may refresh. The refresh reads only: nothing
/// reaches the program, the size, the active claim and the resize
/// generation are untouched, and the driving viewer sees nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_view_only_window_refreshes_without_side_effects() {
    let _g = lock();
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let session_id = spawn_cat_session(daemon.port, "grid-resync-view-only").await;

    // The driver claims and sizes the session.
    let (mut driver, driver_first) = connect(daemon.port, &session_id, false).await;
    send(
        &mut driver,
        serde_json::json!({ "action": "set_active", "active": true, "cols": 100, "rows": 30 }),
        "driver claim",
    )
    .await;
    let marker = "view-only-marker-7hc";
    send(&mut driver, serde_json::json!({ "action": "input", "text": format!("{marker}\r") }), "type")
        .await;
    wait_for_text(&mut driver, marker, "driver").await;
    settle(&mut driver, driver_first.version, Duration::from_millis(500), "driver settle").await;

    // The watcher is a view-only window.
    let (mut watcher, watcher_first) = connect(daemon.port, &session_id, true).await;
    send(&mut watcher, serde_json::json!({ "action": "set_mode", "mode": "viewer" }), "watcher mode")
        .await;
    let watcher_top =
        settle(&mut watcher, watcher_first.version, Duration::from_millis(500), "watcher settle").await;
    settle(&mut driver, 0, Duration::from_millis(300), "driver settle 2").await;

    let before = session_state(&session_id);
    let text_before = term_text(&session_id);
    assert_eq!((before.2, before.3), (100, 30), "the driver's claim sized the session");
    assert_ne!(before.0, 0, "the driver holds the active claim");

    resync(&mut watcher, "view-only resync").await;
    let snap = next_grid(&mut watcher, Duration::from_secs(5), "view-only resync")
        .await
        .expect("a view-only window's resync went unanswered");
    assert_eq!(snap.kind, Kind::Snapshot);
    assert!(snap.binary);
    assert!(snap.text.contains(marker));
    assert!(snap.version >= watcher_top);

    let leaked = grids_within(&mut driver, Duration::from_millis(500), "driver bystander").await;
    assert!(leaked.is_empty(), "the driving viewer must see nothing: {leaked:?}");
    assert_eq!(
        session_state(&session_id),
        before,
        "a refresh must not move the claim, the resize generation or the size"
    );
    assert_eq!(term_text(&session_id), text_before, "a refresh must write nothing to the program");

    close_session(daemon.port, &session_id).await;
}

/// Heavy output with a k1 viewer that never acks: it pauses after its
/// backlog fills, and while paused its refresh is the one frame that gets
/// through. The refresh restamps the floor (nothing at or below it
/// follows) and restarts the ack pacing (frames flow again).
#[tokio::test(flavor = "multi_thread")]
async fn resync_under_heavy_output_with_paused_acks() {
    let _g = lock();
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let session_id = spawn_cat_session(daemon.port, "grid-resync-heavy").await;

    // The typist drains its own socket so the daemon never blocks on it.
    let (typist, _) = connect(daemon.port, &session_id, false).await;
    let (mut typist_tx, mut typist_rx) = typist.split();
    let drain = tokio::spawn(async move { while let Some(Ok(_)) = typist_rx.next().await {} });

    let (mut watcher, watcher_first) = connect(daemon.port, &session_id, true).await;
    // Outwait the watcher's attach settle fence (400 ms), so its backlog
    // pauses instead of being coalesced by the fence.
    let mut top = settle(&mut watcher, watcher_first.version, Duration::from_millis(600), "watcher settle").await;

    let stop = Arc::new(AtomicBool::new(false));
    let typing = {
        let stop = Arc::clone(&stop);
        tokio::spawn(async move {
            for i in 0..1_500u32 {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                let line = format!("heavy-{i:05}-abcdefghijklmnopqrstuvwxyz0123456789\r");
                typist_tx
                    .send(Message::Text(serde_json::json!({ "action": "input", "text": line }).to_string()))
                    .await
                    .expect("typist send");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
    };

    // The watcher never acks: 32 forwarded frames fill its backlog.
    for n in 0..32 {
        let g = next_grid(&mut watcher, Duration::from_secs(10), "watcher backlog")
            .await
            .unwrap_or_else(|| panic!("watcher got only {n} frames under heavy output"));
        top = top.max(g.version);
    }
    // Paused: output keeps flowing but nothing reaches the watcher.
    let while_paused = grids_within(&mut watcher, Duration::from_millis(400), "paused watcher").await;
    assert!(while_paused.is_empty(), "the unacked watcher must be paused: {} frames", while_paused.len());

    resync(&mut watcher, "paused resync").await;
    let snap = next_grid(&mut watcher, Duration::from_secs(5), "paused resync")
        .await
        .expect("a paused watcher's resync went unanswered");
    assert_eq!(snap.kind, Kind::Snapshot, "the frame through a pause is the refresh: {snap:?}");
    assert!(snap.binary);
    assert!(snap.version >= top, "never behind what the watcher had ({} < {top})", snap.version);
    assert!(snap.text.contains("heavy-"), "the refresh carries the live output");

    // Pacing restarted: frames flow again, every one past the floor.
    let after = grids_within(&mut watcher, Duration::from_millis(600), "after resync").await;
    assert!(!after.is_empty(), "the refresh must restart the ack pacing (no frames followed)");
    for g in &after {
        assert!(
            g.version > snap.version,
            "a frame at or below the refresh's floor leaked: {} <= {}",
            g.version,
            snap.version
        );
    }

    stop.store(true, Ordering::SeqCst);
    typing.await.expect("typing task");
    close_session(daemon.port, &session_id).await;
    drain.abort();
}

/// A client mirror, applied the way the renderer applies frames: a full
/// replaces everything, a delta appends its scrollback rows and replaces
/// its damaged rows.
#[derive(Default)]
struct Mirror {
    scrollback: Vec<String>,
    grid: Vec<String>,
    version: u64,
}

fn row_text(runs: &[k2_core::terminal::CellRun]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect::<String>().trim_end().to_string()
}

impl Mirror {
    /// Apply `g`; panics if it goes backwards (a delta at or below the
    /// last applied version, or a full below it).
    fn apply(&mut self, g: &Grid) {
        match &g.payload {
            Payload::Snapshot(s) => {
                assert!(
                    g.version >= self.version,
                    "a full went backwards: {} < {}",
                    g.version,
                    self.version
                );
                self.scrollback = s.scrollback.iter().map(|r| row_text(r)).collect();
                self.grid = s.grid.iter().map(|r| row_text(r)).collect();
            }
            Payload::Delta(d) => {
                assert!(
                    g.version > self.version,
                    "a delta at or below the floor leaked: {} <= {}",
                    g.version,
                    self.version
                );
                self.scrollback.extend(d.scrollback_appended.iter().map(|r| row_text(r)));
                for row in &d.damaged_rows {
                    assert!(row.row < self.grid.len(), "damaged row {} out of range", row.row);
                    self.grid[row.row] = row_text(&row.runs);
                }
            }
        }
        self.version = g.version;
    }

    fn lines(&self) -> Vec<String> {
        self.scrollback.iter().chain(self.grid.iter()).cloned().collect()
    }
}

/// The Term's rows (scrollback then grid), trimmed, read in-process.
fn term_lines(session_id: &str) -> Vec<String> {
    let sid = k2_core::session::SessionId::parse(session_id).expect("session uuid");
    let session = v2_session_map::lookup_by_session_id(&sid)
        .unwrap_or_else(|| panic!("session {session_id} not in v2_session_map"));
    let tm = session.term();
    let t = tm.lock();
    let snap = k2_core::terminal::snapshot_term("resync-probe", &t, 0);
    snap.scrollback.iter().chain(snap.grid.iter()).map(|r| row_text(r)).collect()
}

/// Unpaused viewers (JSON and k1, acking) under a stream of deltas, with
/// refreshes landing while frames are queued: every refresh restamps the
/// floor, nothing at or below it is applied after it, and each client
/// mirror ends up exactly the Term (no duplicated or lost rows).
#[tokio::test(flavor = "multi_thread")]
async fn resync_with_queued_deltas_keeps_the_mirror_exact() {
    let _g = lock();
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let session_id = spawn_cat_session(daemon.port, "grid-resync-queued").await;

    let (typist, _) = connect(daemon.port, &session_id, false).await;
    let (mut typist_tx, mut typist_rx) = typist.split();
    let drain = tokio::spawn(async move { while let Some(Ok(_)) = typist_rx.next().await {} });

    let mut viewers = Vec::new();
    for k1 in [false, true] {
        let (ws, first) = connect(daemon.port, &session_id, k1).await;
        let mut mirror = Mirror::default();
        mirror.apply(&first);
        viewers.push((ws, mirror, k1));
    }

    // Echoed keystrokes with no newline: each frame is a delta for the
    // typed row (rows fill, then wrap and scroll, adding scrollback).
    let typing = tokio::spawn(async move {
        for i in 0..2_400u32 {
            let ch = char::from(b'a' + (i % 26) as u8).to_string();
            typist_tx
                .send(Message::Text(serde_json::json!({ "action": "input", "text": ch }).to_string()))
                .await
                .expect("typist send");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        typist_tx
    });

    // Each viewer reads, acks what it applied, and asks for a refresh
    // every ~120 ms while frames are flowing.
    let mut refreshes = [0usize; 2];
    let mut deltas = [0usize; 2];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    let mut last_ask = tokio::time::Instant::now();
    while tokio::time::Instant::now() < deadline && !typing.is_finished() {
        for (i, (ws, mirror, k1)) in viewers.iter_mut().enumerate() {
            while let Some(g) = next_grid(ws, Duration::from_millis(5), "queued viewer").await {
                mirror.apply(&g);
                match g.kind {
                    Kind::Snapshot => refreshes[i] += 1,
                    Kind::Delta => deltas[i] += 1,
                }
                if *k1 {
                    send(ws, serde_json::json!({ "action": "ack", "version": g.version }), "ack").await;
                }
            }
        }
        if last_ask.elapsed() >= Duration::from_millis(120) {
            last_ask = tokio::time::Instant::now();
            for (ws, _, _) in viewers.iter_mut() {
                resync(ws, "mid-stream resync").await;
            }
        }
    }
    let _typist_tx = typing.await.expect("typing task");

    // Quiet: drain the tail (acking as the renderer does, so the k1
    // viewer's pacing never pauses on the tail), then each mirror must be
    // the Term exactly.
    for (i, (ws, mirror, k1)) in viewers.iter_mut().enumerate() {
        while let Some(g) = next_grid(ws, Duration::from_millis(600), "tail").await {
            mirror.apply(&g);
            if g.kind == Kind::Delta {
                deltas[i] += 1;
            }
            if *k1 {
                send(ws, serde_json::json!({ "action": "ack", "version": g.version }), "ack").await;
            }
        }
        assert!(deltas[i] > 0, "viewer {i}: the stream carried no deltas");
        assert!(refreshes[i] > 0, "viewer {i}: no refresh landed mid-stream");
        assert_eq!(
            mirror.lines(),
            term_lines(&session_id),
            "viewer {i}: the mirror drifted from the Term (duplicated or lost rows)"
        );
    }

    close_session(daemon.port, &session_id).await;
    drain.abort();
}

/// A refresh asked for right after a real resize waits for the emitter's
/// settle window and is answered by the one shared post-settle full: the
/// asker gets exactly one picture (no second private copy), at the new
/// size, never the blank intermediate.
#[tokio::test(flavor = "multi_thread")]
async fn a_resync_during_resize_settle_is_answered_by_the_one_post_settle_full() {
    let _g = lock();
    let daemon = test_harness::start(OWNER_TOKEN).await;
    let session_id = spawn_cat_session(daemon.port, "grid-resync-settle").await;

    let (mut driver, driver_first) = connect(daemon.port, &session_id, false).await;
    let marker = "settle-marker-8kd";
    send(&mut driver, serde_json::json!({ "action": "input", "text": format!("{marker}\r") }), "type")
        .await;
    wait_for_text(&mut driver, marker, "driver").await;
    settle(&mut driver, driver_first.version, Duration::from_millis(400), "driver settle").await;

    let (mut watcher, watcher_first) = connect(daemon.port, &session_id, false).await;
    settle(&mut watcher, watcher_first.version, Duration::from_millis(500), "watcher settle").await;

    // The driver resizes; wait until the Term has it (the resize request
    // is debounced), so the emitter has not seen it yet: cat ignores
    // SIGWINCH and writes nothing.
    send(
        &mut driver,
        serde_json::json!({ "action": "set_active", "active": true, "cols": 100, "rows": 30 }),
        "driver resize",
    )
    .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while (session_state(&session_id).2, session_state(&session_id).3) != (100, 30) {
        assert!(tokio::time::Instant::now() < deadline, "the resize never landed");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // The watcher asks now (held: an unseen resize), then the driver
    // types: the emitter wakes, holds its settle window and closes it
    // with one forced full to every viewer.
    resync(&mut watcher, "resync during settle").await;
    send(&mut driver, serde_json::json!({ "action": "input", "text": "z" }), "wake").await;

    let got = grids_within(&mut watcher, Duration::from_millis(1_500), "watcher").await;
    let fulls: Vec<&Grid> = got.iter().filter(|g| g.kind == Kind::Snapshot).collect();
    assert_eq!(
        fulls.len(),
        1,
        "one picture: the shared post-settle full answers the refresh ({} fulls: {:?})",
        fulls.len(),
        got.iter().map(|g| (g.kind, g.version)).collect::<Vec<_>>()
    );
    match &fulls[0].payload {
        Payload::Snapshot(s) => assert_eq!((s.cols, s.rows), (100, 30), "the post-resize size"),
        Payload::Delta(_) => unreachable!(),
    }
    // The resize cleared the screen; the child's next output ("z") is
    // what the settled picture shows. The blank intermediate has no "z".
    assert!(fulls[0].text.contains('z'), "the picture is the settled screen, not the blank intermediate");

    close_session(daemon.port, &session_id).await;
}
