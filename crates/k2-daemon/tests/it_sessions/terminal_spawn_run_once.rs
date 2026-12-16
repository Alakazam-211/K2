//! 0.47.1: `k2 terminal spawn` runs its command exactly once, in one PTY,
//! with one tab in its own workspace.
//!
//! The 12-03..12-07 field reports (K2 0.46.19 / 0.46.20): a finished
//! release tab started a whole new release when it was reopened, one
//! spawn ran its command in three PTYs, and the tab sometimes never showed
//! in the target workspace. The daemon now owns all of it:
//!
//! - the spawn's key (`slotKey`) runs once; a restored or reopened tab, a
//!   second window or a reconnecting client can only attach to the live
//!   process, and gets 409 `spawn_already_ran` once it ended, even though
//!   the saved `workspace_tab_sessions` row still holds the command;
//! - two or three clients attaching at once share the one PTY;
//! - the spawn writes one attach-only tab (no command) into the session's
//!   own workspace layout.

use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
#[cfg(unix)]
use std::time::{Duration, Instant};

use k2_core::db::init_for_tests;
use k2_daemon::v2_session_map;
use k2_daemon::v2_spawn::{handle_v2_refresh, handle_v2_spawn};
use rusqlite::params;
use serde_json::Value;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

fn lock() -> (k2_core::test_env::StubHome, k2_core::test_env::SerialGuard) {
    let home = k2_core::test_env::StubHome::new("terminal-spawn-run-once");
    (home, k2_core::test_env::serial(&TEST_LOCK))
}

struct Ws {
    id: String,
    workspace_id: String,
    path: PathBuf,
}

fn seed_ws(home: &Path, tag: &str) -> Ws {
    let path = home.join(format!("ws-{tag}-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    std::fs::create_dir_all(&path).expect("workspace dir");
    let id = uuid::Uuid::new_v4().to_string();
    let workspace_id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        params![id, tag, path.to_string_lossy()],
    )
    .expect("seed project");
    conn.execute(
        "INSERT INTO workspaces (id, project_id, name) VALUES (?1, ?2, 'main')",
        params![workspace_id, id],
    )
    .expect("seed workspaces row");
    Ws { id, workspace_id, path }
}

fn json(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("not JSON ({e}): {body}"))
}

/// `POST /cli/terminal/spawn` as the CLI sends it.
fn terminal_spawn(ws: &Ws, command: &str, title: &str) -> Value {
    let mut params = std::collections::HashMap::new();
    params.insert("agent".to_string(), "k2".to_string());
    params.insert("command".to_string(), command.to_string());
    params.insert("title".to_string(), title.to_string());
    let path = ws.path.to_string_lossy().into_owned();
    let r = k2_daemon::terminal_routes::handle_terminal_spawn(&params, &path);
    assert_eq!(r.status, "200 OK", "terminal spawn: {}", r.body);
    json(&r.body)
}

/// What a client's tab sends for the spawn: `/cli/sessions/v2/spawn` under
/// the spawn's key, with whatever command that client holds.
#[cfg(unix)]
fn client_spawn(key: &str, ws: &Ws, command: Option<&str>) -> (String, Value) {
    let body = serde_json::json!({
        "agent_name": key,
        "cwd": ws.path.to_string_lossy(),
        "command": command,
        "cols": 80,
        "rows": 24,
    });
    let r = handle_v2_spawn(body.to_string().as_bytes());
    (r.status.to_string(), json(&r.body))
}

fn live(key: &str) -> bool {
    v2_session_map::lookup_by_agent_name(key).is_some_and(|s| s.is_child_alive())
}

fn sessions_in(ws: &Ws) -> Vec<String> {
    let path = ws.path.to_string_lossy().into_owned();
    k2_daemon::session_lookup::snapshot_all()
        .into_iter()
        .filter(|(_, s)| s.cwd() == path)
        .map(|(k, _)| k)
        .collect()
}

fn reap(keys: &[String]) {
    for k in keys {
        if let Some(s) = v2_session_map::unregister(k) {
            s.kill();
        }
    }
    v2_session_map::clear_for_tests();
}

fn layout(ws: &Ws) -> Value {
    let raw = k2_core::db_ops::workspace_layout_load(&ws.id, &ws.workspace_id)
        .expect("layout load")
        .unwrap_or_else(|| panic!("no saved layout for {}", ws.id));
    json(&raw)
}

fn tabs_holding(layout: &Value, pg: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut scan = |tabs: &Value| {
        for t in tabs.as_array().into_iter().flatten() {
            if t["paneGroups"].get(pg).is_some() {
                out.push(t.clone());
            }
        }
    };
    scan(&layout["tabs"]);
    for g in layout["extraGroups"].as_array().into_iter().flatten() {
        scan(&g["tabs"]);
    }
    out
}

#[cfg(unix)]
fn marker_lines(marker: &Path) -> usize {
    std::fs::read_to_string(marker).map(|s| s.lines().count()).unwrap_or(0)
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restored_tab_never_runs_the_spawned_command_again() {
    let (home, _g) = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let ws = seed_ws(home.path(), "once");
    let marker = ws.path.join("ran.txt");
    let script = ws.path.join("release.sh");
    k2_core::test_env::write_executable(&script, &format!("#!/bin/sh\necho ran >> '{}'\n", marker.display()));
    let script_s = script.to_string_lossy().into_owned();
    // Quoted: a command line, as a release launcher passes it (it runs
    // under the login shell, `-lc`; a path with a space stays one word).
    let command = format!("'{script_s}'");

    let out = terminal_spawn(&ws, &command, "Release");
    let key = out["slotKey"].as_str().unwrap_or_else(|| panic!("spawn answer names its key: {out}")).to_string();
    assert!(key.starts_with("terminal-k2-"), "the spawn key: {key}");

    // It runs once and ends.
    let deadline = Instant::now() + Duration::from_secs(15);
    while (marker_lines(&marker) < 1 || live(&key)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(marker_lines(&marker), 1, "the command ran once");
    assert!(!live(&key), "the command ended");

    // The saved row still holds the command: before 0.47.1 an empty-command
    // spawn under this key replayed it.
    let saved: Option<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT args_json FROM workspace_tab_sessions WHERE project_id = ?1 AND agent_name = ?2",
            params![ws.id, key],
            |r| r.get(0),
        )
        .ok()
        .flatten()
    };
    assert!(
        saved.as_deref().is_some_and(|a| a.contains("release.sh")),
        "the tab row keeps the command line: {saved:?}"
    );

    // Restoring the tab (app restart, workspace switch, reconnect): the
    // daemon-written tab attaches by key with no command.
    let (status, body) = client_spawn(&key, &ws, None);
    assert_eq!(status, "409 Conflict", "a restored tab is refused: {body}");
    assert_eq!(body["error"], "spawn_already_ran");
    assert!(body["message"].as_str().is_some_and(|m| !m.is_empty()), "a sentence for the pane: {body}");
    // A client still holding the command (an old window) is refused too.
    let (status, body) = client_spawn(&key, &ws, Some("/bin/sh"));
    assert_eq!(status, "409 Conflict", "a client sending the command again is refused: {body}");
    // Refresh never kills and re-runs it.
    let r = handle_v2_refresh(serde_json::json!({ "agent_name": key, "cwd": ws.path.to_string_lossy() }).to_string().as_bytes());
    assert_eq!(r.status, "409 Conflict", "refresh is refused: {}", r.body);

    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(marker_lines(&marker), 1, "nothing ran the command a second time");
    assert!(v2_session_map::lookup_by_agent_name(&key).is_none(), "no session under the key");
    reap(&[key]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_spawn_is_one_pty_and_one_tab_with_three_clients() {
    let (home, _g) = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let ws = seed_ws(home.path(), "three");
    let cat = k2_core::test_env::pty_idle_program("cat");

    let out = terminal_spawn(&ws, &cat, "Long job");
    let key = out["slotKey"].as_str().unwrap_or_else(|| panic!("spawn answer names its key: {out}")).to_string();
    let sid = out["terminalId"].as_str().expect("terminalId").to_string();
    assert!(live(&key), "the spawn runs");
    assert_eq!(out["tab"]["workspace"], ws.id.as_str(), "the tab went to the session's workspace: {out}");

    // Three clients (two windows and a phone) open the tab at once; one of
    // them still holds a different command. All attach to the one PTY.
    let mut handles = Vec::new();
    for i in 0..3 {
        let key = key.clone();
        let cwd = ws.path.to_string_lossy().into_owned();
        handles.push(tokio::task::spawn_blocking(move || {
            let command = if i == 2 { Some("/bin/sh") } else { None };
            let body = serde_json::json!({ "agent_name": key, "cwd": cwd, "command": command, "cols": 90, "rows": 30 });
            let r = handle_v2_spawn(body.to_string().as_bytes());
            (r.status.to_string(), r.body)
        }));
    }
    for h in handles {
        let (status, body) = h.await.expect("client task");
        assert_eq!(status, "200 OK", "a client attaches: {body}");
        let v = json(&body);
        assert_eq!(v["reused"], true, "attached, not spawned: {body}");
        assert_eq!(v["sessionId"], sid.as_str(), "the same PTY: {body}");
    }
    assert_eq!(sessions_in(&ws), vec![key.clone()], "exactly one PTY for the spawn");
    assert_eq!(
        v2_session_map::lookup_by_agent_name(&key).map(|s| s.session_id.to_string()),
        Some(sid.clone()),
        "the first PTY was never replaced"
    );

    // Refresh while it runs: refused, the PTY untouched.
    let r = handle_v2_refresh(serde_json::json!({ "agent_name": key, "cwd": ws.path.to_string_lossy() }).to_string().as_bytes());
    assert_eq!(r.status, "409 Conflict", "refresh is refused: {}", r.body);
    assert!(live(&key), "refresh left the spawn running");

    // One tab, in this workspace's saved layout, attach-only.
    let l = layout(&ws);
    let tabs = tabs_holding(&l, &sid);
    assert_eq!(tabs.len(), 1, "one tab for the spawn: {l}");
    let item = &tabs[0]["paneGroups"][&sid]["items"][0];
    assert_eq!(item["attachAgentName"], key.as_str(), "the tab attaches by the spawn key: {l}");
    assert!(item.get("command").is_none() && item.get("args").is_none(), "the tab never holds the command: {l}");
    assert_eq!(tabs[0]["title"], "Long job");

    reap(&[key]);
}
