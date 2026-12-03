//! Plan 4b v6 in the daemon: a Claude spawn of a workspace that accepted
//! carries `--settings <const>` (both spawn paths, exec argv only), and a
//! Claude that stops at start says why on its Thread. The "Claude" is a
//! fake (`K2_TEST_AGENT_SHIM_DIR`): it writes its argv to a file, prints a
//! managed-policy refusal and exits 1. Claude's managed-settings file is a
//! system path (not under HOME), so no real policy is tried: the fake's
//! refusal stands in for one.

use super::*;
use k2_core::cli_folder_trust::bypass_consent::{self, SETTINGS_FLAG, SKIP_PROMPT_SETTINGS};
use k2_core::db::schema::WorkspaceSession;

const REFUSAL: &str = "Bypass Permissions mode is disabled by your organization's managed settings.";

#[test]
fn last_words_are_the_last_plain_lines_bounded() {
    let rows: Vec<String> = ["", "╭──────────╮", "│ Welcome  │", "╰──────────╯", "", "Error: settings refused", "   ", "bye\u{7}"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert_eq!(last_words(&rows).as_deref(), Some("Welcome Error: settings refused bye"));
    assert_eq!(last_words(&["".into(), "──".into()]), None);
    let many: Vec<String> = (0..20).map(|i| format!("line {i}")).collect();
    assert_eq!(last_words(&many).as_deref(), Some("line 14 line 15 line 16 line 17 line 18 line 19"), "at most {MAX_LINES} lines");
    let long = vec!["x".repeat(2000)];
    let w = last_words(&long).expect("words");
    assert_eq!(w.chars().count(), MAX_CHARS);
    assert!(w.ends_with('…'));
}

#[test]
fn the_row_says_claude_stopped_at_start_in_its_words() {
    assert_eq!(notice_text(Tool::Claude, Some(REFUSAL)), format!("Claude stopped at start: {REFUSAL}"));
    assert_eq!(notice_text(Tool::Claude, None), "Claude stopped at start and said nothing on its screen.");
}

#[test]
fn only_claude_and_only_a_failing_exit_inside_the_window() {
    assert!(Watch::for_program(Some("codex")).is_none());
    assert!(Watch::for_program(Some("zsh")).is_none());
    assert!(Watch::for_program(None).is_none());
    let w = Watch::for_program(Some("/usr/local/bin/claude")).expect("claude is watched");
    let now = Instant::now();
    assert!(w.stopped_at_start(Some(1), now));
    assert!(!w.stopped_at_start(Some(0), now), "a clean exit says nothing");
    assert!(!w.stopped_at_start(None, now), "a session K2 ended (a signal) says nothing");
    assert!(!w.stopped_at_start(Some(1), now + START_WINDOW + Duration::from_secs(1)), "later is not at start");
    let interactive = vec!["--dangerously-skip-permissions".to_string()];
    assert!(Watch::for_session("6f1c9a8e-0000-4000-8000-000000000001", Some("claude"), &interactive).is_some());
    assert!(Watch::for_session("tab-x", Some("claude"), &interactive).is_some());
    assert!(Watch::for_session("ws:hb:daily", Some("claude"), &interactive).is_none(), "a heartbeat lane has its own notice");
    assert!(Watch::for_session("api-owner-1", Some("claude"), &interactive).is_none());
    assert!(Watch::for_session("tab-x", Some("claude"), &["--print".to_string()]).is_none(), "a one-shot run");
}

/// A registered workspace with a pinned chat (its Thread), under the temp HOME.
fn workspace(home: &crate::test_support::TempHome, tag: &str) -> (String, String, String) {
    let handle = format!("{tag}{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let dir = home.path().join(&handle);
    std::fs::create_dir_all(&dir).expect("workspace dir");
    let path = dunce::canonicalize(&dir).expect("canonical").to_string_lossy().into_owned();
    let id = uuid::Uuid::new_v4().to_string();
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT INTO projects (id, name, path, handle) VALUES (?1, ?2, ?3, ?2)",
        rusqlite::params![id, handle, path],
    )
    .expect("insert project");
    let conv = uuid::Uuid::new_v4().to_string();
    WorkspaceSession::upsert(&conn, &format!("ws-{conv}"), &id, None, Some(&conv), "claude", "system", "running").expect("pin");
    (id, path, handle)
}

/// The fake Claude: argv (NUL-separated) to `<dir>/argv-<n>`, the refusal, exit 1.
fn fake_claude(home: &crate::test_support::TempHome) -> (k2_core::test_env::EnvVar, std::path::PathBuf) {
    let dir = home.path().join("agent-shims");
    std::fs::create_dir_all(&dir).expect("shim dir");
    let out = home.path().join("argv");
    std::fs::create_dir_all(&out).expect("argv dir");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\0' \"$@\" > \"{}/argv-$$\"\necho \"{REFUSAL}\"\nsleep 1\nexit 1\n",
        out.display()
    );
    k2_core::test_env::write_executable(&dir.join("claude"), &script);
    (k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &dir), out)
}

/// The argv the fake was started with, once it wrote it.
fn argv_written(dir: &std::path::Path, before: &[std::path::PathBuf]) -> Vec<String> {
    for _ in 0..100 {
        let now: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| !before.contains(p)).collect();
        if let Some(p) = now.first() {
            std::thread::sleep(Duration::from_millis(100));
            let raw = std::fs::read(p).expect("argv");
            return raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the fake claude never started");
}

fn files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).collect()
}

/// K2's rows on `handle`'s Thread with the stop-at-start code.
fn stop_rows(handle: &str) -> Vec<serde_json::Value> {
    let params: std::collections::HashMap<String, String> = [("addr".to_string(), handle.to_string())].into_iter().collect();
    let Some(r) = crate::overlay_routes::dispatch("/cli/thread", &params) else {
        return Vec::new();
    };
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap_or_default();
    v["items"]
        .as_array()
        .map(|a| a.iter().filter(|i| i["doc"]["systemNotice"]["code"] == NOTICE_CODE).cloned().collect())
        .unwrap_or_default()
}

fn wait_for_row(handle: &str) -> serde_json::Value {
    for _ in 0..100 {
        if let Some(r) = stop_rows(handle).into_iter().next() {
            return r;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("no stop-at-start row on {handle}'s Thread");
}

fn pair_at(args: &[String]) -> Option<usize> {
    args.iter().position(|a| a == SETTINGS_FLAG)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_accepted_workspace_spawns_with_the_pair_and_a_stop_at_start_reaches_the_thread() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    crate::vault::ensure_test_vault();
    let (_shim, out) = fake_claude(&home);

    // The pinned chat's path (spawn.rs), with the accept: exactly the pair,
    // byte-equal to the const, right after the bypass flag.
    let (id, path, handle) = workspace(&home, "bpa");
    bypass_consent::accept(&id, "rosa").expect("accept");
    let before = files(&out);
    let started = crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: id.clone(),
        project_id: Some(id.clone()),
        cwd: path.clone(),
        command: Some("claude".into()),
        args: Some(vec!["--dangerously-skip-permissions".into()]),
        cols: 120,
        rows: 40,
        ..Default::default()
    });
    assert!(started.is_ok(), "{:?}", started.err());
    let argv = argv_written(&out, &before);
    let i = pair_at(&argv).unwrap_or_else(|| panic!("no {SETTINGS_FLAG}: {argv:?}"));
    assert_eq!(argv[i - 1], "--dangerously-skip-permissions", "{argv:?}");
    assert_eq!(argv[i + 1].as_bytes(), SKIP_PROMPT_SETTINGS.as_bytes(), "{argv:?}");
    assert_eq!(argv.iter().filter(|a| a.as_str() == SETTINGS_FLAG).count(), 1);
    let row = wait_for_row(&handle);
    assert_eq!(row["doc"]["body"], format!("Claude stopped at start: {REFUSAL}"), "{row}");
    assert_eq!(row["doc"]["author"], serde_json::json!({"kind": "system", "login": "k2"}), "{row}");
    assert_eq!(row["doc"]["systemNotice"]["actions"][0]["id"], "open_terminal", "{row}");
    assert_eq!(stop_rows(&handle).len(), 1, "one row");

    // A tab of another workspace with no accept (v2_spawn.rs): no pair, and
    // its stop at start reaches its own Thread too.
    let (other, other_path, other_handle) = workspace(&home, "bpb");
    let before = files(&out);
    let agent = format!("tab-{}", uuid::Uuid::new_v4());
    let body = serde_json::json!({
        "agent_name": agent,
        "cwd": other_path,
        "command": "claude",
        "args": ["--dangerously-skip-permissions"],
    });
    let r = crate::v2_spawn::handle_v2_spawn(body.to_string().as_bytes());
    assert_eq!(r.status, "200 OK", "{}", r.body);
    // While it runs: the Thread its agent reads (a tab of Claude is a
    // sidecar with its own Thread, else the workspace's).
    let sid = serde_json::from_str::<serde_json::Value>(&r.body).expect("json")["sessionId"].as_str().unwrap_or_default().to_string();
    let thread = crate::cell_identity::sidecar_thread_addr(&other, &sid).unwrap_or_else(|| other_handle.clone());
    let argv = argv_written(&out, &before);
    assert!(pair_at(&argv).is_none(), "no record, no option: {argv:?}");
    assert_eq!(argv[0], "--dangerously-skip-permissions", "{argv:?}");
    let row = wait_for_row(&thread);
    assert_eq!(row["doc"]["body"], format!("Claude stopped at start: {REFUSAL}"), "{row}");
    assert!(stop_rows(&handle).len() == 1, "the first workspace's Thread got nothing more");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_durable_argv_never_carries_the_pair() {
    let home = crate::test_support::TempHome::new();
    k2_core::db::init_for_tests();
    let dir = home.path().join("agent-shims");
    std::fs::create_dir_all(&dir).expect("shim dir");
    k2_core::test_env::write_executable(&dir.join("claude"), "#!/bin/sh\nexec cat\n");
    let _shim = k2_core::test_env::EnvVar::set("K2_TEST_AGENT_SHIM_DIR", &dir);
    let (id, path, _handle) = workspace(&home, "bpd");
    bypass_consent::accept(&id, "rosa").expect("accept");
    let out = crate::spawn::spawn_agent_session_v2_blocking(crate::spawn::SpawnWorkspaceSessionRequest {
        agent_name: id.clone(),
        project_id: Some(id.clone()),
        cwd: path,
        command: Some("claude".into()),
        args: Some(vec!["--dangerously-skip-permissions".into()]),
        cols: 80,
        rows: 24,
        ..Default::default()
    })
    .expect("spawn");
    let live = crate::v2_session_map::lookup_by_agent_name(&id).expect("live");
    assert!(pair_at(&live.args).is_none(), "session args are the durable argv: {:?}", live.args);
    let meta = live.ptyd_meta().map(|m| m.to_string()).unwrap_or_default();
    assert!(!meta.contains(SETTINGS_FLAG), "the adoption meta never carries it: {meta}");
    let _ = out;
    if let Some(s) = crate::v2_session_map::unregister(&id) {
        s.kill();
    }
}

/// No log line carries the pair: in `spawn.rs` the exec argv is logged
/// before the pair is added, and in `v2_spawn.rs` nothing after the add
/// logs the exec argv (only the durable argv is read after it).
#[test]
fn no_log_line_carries_the_pair() {
    let spawn = include_str!("spawn.rs");
    let logged = spawn.find("[daemon/spawn] v2 exec canonical_key=").expect("the exec log line");
    let added = spawn.find("bypass_consent::apply_to_spawn(").expect("the add");
    assert!(logged < added, "spawn.rs logs the exec argv before the pair is added");
    let v2 = include_str!("v2_spawn.rs");
    let added = v2.find("bypass_consent::apply_to_spawn(").expect("the add");
    let rest = &v2[added..];
    let end = rest.find("\n}\n").unwrap_or(rest.len());
    let after = &rest[..end];
    for (i, _) in after.match_indices("log_debug!(") {
        let call = &after[i..after[i..].find(");").map_or(after.len(), |e| i + e)];
        assert!(!call.contains("cfg.args"), "v2_spawn.rs logs the exec argv after the add: {call}");
    }
}
