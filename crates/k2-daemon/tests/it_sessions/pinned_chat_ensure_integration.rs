//! K2SO 0.39.39 — daemon-owned pinned-chat session lifecycle (Phase 1).
//!
//! Pins the `POST /cli/workspace/ensure-pinned-chat` find-or-spawn
//! contract (`crate::pinned_chat::ensure_pinned_chat`):
//!
//!   - A never-chatted workspace spawns FRESH: resumedExisting=false,
//!     argv carries `--session-id <new>`, the session registers under
//!     the canonical `<project_id>` key, and active_terminal_id is
//!     stamped.
//!   - A second ensure WITHOUT forceRespawn returns reused=true with
//!     the SAME session id — no duplicate spawn (the atomic
//!     allocate+register that closes the #682 dup-`--session-id` race).
//!   - An ensure WITH forceRespawn unregisters the existing session
//!     (emitting SessionRemoved) and respawns (emitting SessionAdded),
//!     yielding a NEW session id and re-stamping active_terminal_id.
//!
//! Self-contained: shadows `claude` with a temp-dir shim that `exec`s
//! `cat` (a long-lived stdin reader) so no real claude binary / API
//! call is involved. The daemon PTY spawn enriches the child PATH from
//! the test process's PATH (`daemon_pty.rs` PATH-enrichment), which we
//! prepend the shim dir to.

use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};

use k2_core::db::init_for_tests;
use k2_core::terminal::{DaemonPtyConfig, DaemonPtySession};
use k2_daemon::pinned_chat::ensure_pinned_chat;
use k2_daemon::session_events::{self, SessionEvent};
use k2_daemon::v2_session_map;

static TEST_LOCK: StdMutex<()> = StdMutex::new(());

/// This binary's lock, under a stub `$HOME` (never the real one: these tests
/// mint passports into `~/.k2/hook-sessions.json`). The env lock first, then
/// the module lock (`k2_core::test_env::serial`'s order).
fn lock() -> (k2_core::test_env::StubHome, k2_core::test_env::SerialGuard) {
    let home = k2_core::test_env::StubHome::new("pinned-chat-ensure");
    (home, k2_core::test_env::serial(&TEST_LOCK))
}

/// Create a `claude` shim that execs `cat` and prepend its dir to the
/// test process's PATH so the daemon PTY spawn (which enriches the
/// child PATH from `std::env::var("PATH")`) finds it first. Returns the
/// shim dir so the caller can keep it alive for the test's duration.
fn install_claude_shim() -> PathBuf {
    let shim_dir = std::env::temp_dir().join(format!(
        "k2-pinned-chat-shim-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&shim_dir).unwrap();
    let shim = shim_dir.join("claude");
    // `cat` with no args reads stdin until EOF → long-lived PTY child.
    k2_core::test_env::write_executable(&shim, "#!/bin/sh\nexec cat\n");

    let prev = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", k2_core::test_env::path_list_prepend(&shim_dir, &prev));
    register_shim_dir(&shim_dir);
    shim_dir
}

/// Spawn guard (2026-09-12): the daemon resolves agent basenames ONLY
/// inside `K2_TEST_AGENT_SHIM_DIR` — the login-shell PATH used to beat the
/// PATH prepend above and exec the REAL `~/.local/bin/claude`, which under
/// this test's temp HOME opened a browser OAuth login. Newest dir first.
fn register_shim_dir(shim_dir: &std::path::Path) {
    let prev_shim = std::env::var("K2_TEST_AGENT_SHIM_DIR").unwrap_or_default();
    let shim_list = if prev_shim.is_empty() {
        shim_dir.display().to_string()
    } else {
        k2_core::test_env::path_list_prepend(&shim_dir, &prev_shim)
    };
    std::env::set_var("K2_TEST_AGENT_SHIM_DIR", shim_list);
}

fn setup_project(workspace_id: &str, name: &str) -> PathBuf {
    let project_path = std::env::temp_dir().join(format!(
        "k2-pinned-chat-test-{}-{}-{}",
        workspace_id,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&project_path);
    std::fs::create_dir_all(&project_path).unwrap();

    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "INSERT OR REPLACE INTO projects (id, path, name, agent_mode) \
         VALUES (?1, ?2, ?3, 'custom')",
        rusqlite::params![workspace_id, project_path.to_string_lossy().as_ref(), name,],
    )
    .unwrap();
    project_path
}

fn active_terminal_id(workspace_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceSession::get(&conn, workspace_id)
        .unwrap()
        .and_then(|row| row.active_terminal_id)
}

/// Read `workspace_sessions.session_id` (the pinned-chat identity SSOT)
/// for a workspace.
fn saved_session_id(workspace_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceSession::get(&conn, workspace_id)
        .unwrap()
        .and_then(|row| row.session_id)
}

/// Override `$HOME` for the duration of a test so the resolver's
/// on-disk probes (`claude_session_file_exists`,
/// `newest_claude_session_on_disk`) read a controlled
/// `~/.claude/projects` tree instead of the developer's real one.
/// Restores the prior `$HOME` on drop. Mirrors the `U6HomeGuard`
/// pattern in `chat_history.rs`'s unit tests.
struct HomeGuard {
    original: Option<std::ffi::OsString>,
    home: PathBuf,
}

impl HomeGuard {
    fn new(label: &str) -> Self {
        let home = std::env::temp_dir().join(format!(
            "k2-pinned-chat-home-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let original = std::env::var_os("HOME");
        std::env::set_var("HOME", &home);
        Self { original, home }
    }
}

impl Drop for HomeGuard {
    fn drop(&mut self) {
        match self.original.take() {
            Some(v) => std::env::set_var("HOME", v),
            None => std::env::remove_var("HOME"),
        }
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

/// Write a non-empty Claude session `.jsonl` on disk under
/// `$HOME/.claude/projects/<hash>/<session_id>.jsonl` so the resolver's
/// `claude_session_file_exists` happy path (and the
/// `newest_claude_session_on_disk` converge fallback) find a real prior
/// conversation. The shim `claude` (which just execs `cat`) never writes
/// a `.jsonl`, so the test must seed disk truth itself.
fn write_on_disk_session(project_path: &str, session_id: &str) {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
    let root = k2_core::chat_history::resolve_root_project_path(project_path);
    let hash = k2_core::chat_history::claude_project_hash(root);
    let dir = home.join(".claude").join("projects").join(&hash);
    std::fs::create_dir_all(&dir).unwrap();
    // Non-empty: `newest_claude_session_on_disk` skips 0-byte files
    // (never-run pre-allocations) and `--resume` rejects them.
    std::fs::write(
        dir.join(format!("{session_id}.jsonl")),
        b"{\"cwd\":\"/x\",\"sessionId\":\"seed\"}\n",
    )
    .unwrap();
}

/// Force `workspace_sessions.session_id` (the SSOT) to a known value so
/// a test can assert restart-recovery / resolve reads it.
fn set_saved_session_id(workspace_id: &str, session_id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    // The row may not exist yet (cold workspace); INSERT-or-UPDATE on the
    // project_id-UNIQUE key, mirroring the resolver's own upsert shape.
    let row_id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at) \
         VALUES (?1, ?2, ?3, 'claude', 'user', 'running', unixepoch()) \
         ON CONFLICT(project_id) DO UPDATE SET session_id = ?3",
        rusqlite::params![row_id, workspace_id, session_id],
    )
    .unwrap();
}

// ─────────────────────────────────────────────────────────────────────
// Fresh spawn on a never-chatted workspace.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_fresh_spawns_and_registers() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _shim = install_claude_shim();

    let workspace_id = "pinned-fresh-ws";
    let project = setup_project(workspace_id, "fresh");
    let project_path = project.to_string_lossy().into_owned();

    let out = ensure_pinned_chat(&project_path, false, false)
        .expect("ensure should succeed on a never-chatted workspace");

    assert!(!out.reused, "cold workspace must spawn fresh");
    assert!(
        !out.resumed_existing,
        "never-chatted workspace must pre-allocate a fresh session (--session-id), not --resume"
    );
    assert_eq!(out.command, "claude");
    assert!(
        out.args.iter().any(|a| a == "--session-id"),
        "fresh spawn argv must carry --session-id, got: {:?}",
        out.args
    );
    assert!(
        !out.args.iter().any(|a| a == "--resume"),
        "fresh spawn must NOT carry --resume, got: {:?}",
        out.args
    );
    assert!(!out.session_id.is_empty());
    assert!(!out.claude_session_id.is_empty());

    // Registered under the canonical bare-`<project_id>` key.
    let live = v2_session_map::lookup_by_agent_name(workspace_id);
    assert!(
        live.is_some(),
        "v2_session_map missing canonical key {workspace_id} after ensure"
    );
    assert_eq!(live.unwrap().session_id.to_string(), out.session_id);

    // active_terminal_id stamped.
    assert_eq!(
        active_terminal_id(workspace_id).as_deref(),
        Some(out.session_id.as_str()),
        "workspace_sessions.active_terminal_id must equal the fresh session id"
    );

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// Idempotency: second ensure without forceRespawn reuses.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_second_call_reuses_no_duplicate() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _shim = install_claude_shim();

    let workspace_id = "pinned-reuse-ws";
    let project = setup_project(workspace_id, "reuse");
    let project_path = project.to_string_lossy().into_owned();

    let first = ensure_pinned_chat(&project_path, false, false).expect("first ensure");
    assert!(!first.reused, "first call must be a fresh spawn");

    let second = ensure_pinned_chat(&project_path, false, false).expect("second ensure");
    assert!(
        second.reused,
        "second ensure without forceRespawn must reuse the live session"
    );
    assert_eq!(
        second.session_id, first.session_id,
        "reused session id must match the original — no duplicate spawn"
    );

    // Exactly ONE map entry for the canonical key.
    let count = v2_session_map::snapshot()
        .into_iter()
        .filter(|(k, _)| k == workspace_id)
        .count();
    assert_eq!(count, 1, "exactly one canonical entry, got {count}");

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// forceRespawn: unregister (Removed) + respawn (Added), new id, re-stamp.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_force_respawn_replaces_and_emits_removed_then_added() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _shim = install_claude_shim();

    let workspace_id = "pinned-force-ws";
    let project = setup_project(workspace_id, "force");
    let project_path = project.to_string_lossy().into_owned();

    let first = ensure_pinned_chat(&project_path, false, false).expect("first ensure");
    assert!(!first.reused);
    let original_session = first.session_id.clone();
    assert_eq!(
        active_terminal_id(workspace_id).as_deref(),
        Some(original_session.as_str())
    );

    // Subscribe BEFORE the force-respawn so we capture both events.
    let mut rx = session_events::subscribe();

    let respawned = ensure_pinned_chat(&project_path, true, false).expect("force_respawn ensure");
    assert!(
        !respawned.reused,
        "force_respawn must spawn fresh, not reuse"
    );
    assert_ne!(
        respawned.session_id, original_session,
        "force_respawn must yield a NEW daemon session id"
    );

    // Drain the bus for ~1s; assert we saw SessionRemoved for the
    // original session id THEN SessionAdded for the new one, in order.
    let mut saw_removed_first = false;
    let mut saw_added_after = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(SessionEvent::SessionRemoved { agent_name, .. }))
                if agent_name == workspace_id =>
            {
                if !saw_added_after {
                    saw_removed_first = true;
                }
            }
            Ok(Ok(SessionEvent::SessionAdded {
                agent_name,
                session_id,
                ..
            })) if agent_name == workspace_id => {
                if saw_removed_first && session_id == respawned.session_id {
                    saw_added_after = true;
                    break;
                }
            }
            Ok(Ok(_)) => continue, // contamination from another test
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(_)) => break,
            Err(_) => break,
        }
    }
    assert!(
        saw_removed_first,
        "force_respawn must emit SessionRemoved for the canonical key"
    );
    assert!(
        saw_added_after,
        "force_respawn must emit SessionAdded (after Removed) for the new session"
    );

    // active_terminal_id re-stamped to the new session.
    assert_eq!(
        active_terminal_id(workspace_id).as_deref(),
        Some(respawned.session_id.as_str()),
        "active_terminal_id must be re-stamped to the respawned session id"
    );

    // Exactly one canonical entry remains, pointing at the new session.
    let live = v2_session_map::lookup_by_agent_name(workspace_id)
        .expect("canonical entry must exist after respawn");
    assert_eq!(live.session_id.to_string(), respawned.session_id);

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// Error: unregistered workspace.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_errors_when_workspace_unregistered() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();

    let result = ensure_pinned_chat("/tmp/k2-pinned-chat-not-registered", false, false);
    assert!(result.is_err());
    assert!(
        result.unwrap_err().contains("project not registered"),
        "error must explain the cause"
    );
}

// ─────────────────────────────────────────────────────────────────────
// GH#24 regression lock (pinned-chat-identity-ssot PRD §8): a reused PTY
// `ensure` returns a STABLE claudeSessionId across N calls when a real
// session exists on disk. The old defect re-minted an unconfirmed id on
// every resolve (a reused PTY never ran it → JSONL absent forever →
// re-mint loop on remote/companion clients). With a non-empty `.jsonl`
// seeded on disk + the SSOT pointing at it, every resolve must converge
// to the SAME id.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_reused_returns_stable_session_id_across_calls() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("stable");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-stable-ws";
    let project = setup_project(workspace_id, "stable");
    let project_path = project.to_string_lossy().into_owned();

    // Seed a REAL prior conversation: an on-disk `.jsonl` + the SSOT
    // pointing at it. This is the Detached state the pinned chat resumes.
    let seeded = "11111111-2222-3333-4444-555555555555";
    write_on_disk_session(&project_path, seeded);
    set_saved_session_id(workspace_id, seeded);

    // First ensure: resolver hits the happy path (saved id's JSONL is on
    // disk) → --resume <seeded>, fresh spawn under the canonical key.
    let first = ensure_pinned_chat(&project_path, false, false).expect("first ensure");
    assert!(!first.reused, "first call spawns fresh");
    assert!(
        first.resumed_existing,
        "a workspace with an on-disk session must --resume, not mint"
    );
    assert_eq!(
        first.claude_session_id, seeded,
        "first resolve must resume the seeded on-disk session"
    );
    assert!(
        first.args.iter().any(|a| a == seeded),
        "argv must carry the seeded id, got: {:?}",
        first.args
    );

    // N more ensures REUSE the live PTY. The id must NOT drift — the
    // GH#24 regression lock. Each call re-resolves; with the JSONL still
    // on disk the resolver converges to the same id every time.
    for n in 0..3 {
        let again = ensure_pinned_chat(&project_path, false, false).expect("reused ensure");
        assert!(again.reused, "call #{n} must reuse the live PTY");
        assert_eq!(
            again.session_id, first.session_id,
            "reused daemon session id must be stable (call #{n})"
        );
        assert_eq!(
            again.claude_session_id, seeded,
            "claudeSessionId must be STABLE across reused calls (call #{n}) — GH#24 regression lock"
        );
    }

    // The SSOT was never overwritten with an unconfirmed mint.
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(seeded),
        "workspace_sessions.session_id (SSOT) must still hold the seeded id"
    );

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// #681 lock (kept green): a brand-new workspace with NO on-disk session
// still MINTS a fresh `--session-id` and reports resumedExisting=false,
// even with a HomeGuard pointing at an empty `~/.claude/projects`.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_brand_new_mints_with_no_on_disk_session() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("mint");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-mint-ws";
    let project = setup_project(workspace_id, "mint");
    let project_path = project.to_string_lossy().into_owned();

    // No write_on_disk_session: the workspace is genuinely Absent.
    let out = ensure_pinned_chat(&project_path, false, false).expect("ensure on brand-new ws");
    assert!(
        !out.resumed_existing,
        "Absent workspace must MINT (--session-id), not --resume (#681)"
    );
    assert!(
        out.args.iter().any(|a| a == "--session-id"),
        "argv must carry --session-id, got: {:?}",
        out.args
    );
    assert!(
        !out.args.iter().any(|a| a == "--resume"),
        "argv must NOT carry --resume on a brand-new mint, got: {:?}",
        out.args
    );

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// Phase 2 lock (pinned-chat-identity-ssot PRD §4.3.1): restart-recovery
// for the pinned chat resumes from `workspace_sessions.session_id` (the
// SSOT), NOT `workspace_tab_sessions`. We simulate a daemon restart:
// the v2 map is empty, the SSOT holds the prior conversation id, and
// `handle_v2_spawn` lands with an empty command (the renderer's
// canonical re-spawn shape). The recovered PTY must run
// `claude ... --resume <ssot-id>`.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_recovery_resumes_pinned_chat_from_ssot() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("recover");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-recover-ws";
    let project = setup_project(workspace_id, "recover");
    let project_path = project.to_string_lossy().into_owned();

    // Prior conversation: on-disk JSONL + SSOT. NO workspace_tab_sessions
    // row is written (Phase 3 stops booking it for the pinned chat), so
    // recovery MUST source the resume id from the SSOT alone.
    let prior = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    write_on_disk_session(&project_path, prior);
    set_saved_session_id(workspace_id, prior);

    // Daemon "restart": the in-memory map is empty (clear above). The
    // renderer re-spawns the canonical pinned chat with an EMPTY command
    // (the v2 default for a restored canonical session) keyed on the bare
    // project_id. The restart-recovery branch must splice
    // `--resume <prior>` from workspace_sessions.session_id.
    let body = serde_json::json!({
        "agent_name": workspace_id,
        "cwd": project_path,
        // command intentionally absent → recovery branch fires.
    })
    .to_string();
    let resp = k2_daemon::v2_spawn::handle_v2_spawn(body.as_bytes());
    assert_eq!(
        resp.status, "200 OK",
        "recovery spawn must succeed, got: {} / {}",
        resp.status, resp.body
    );

    // Inspect the live session's argv: it must carry `--resume <prior>`
    // sourced from the SSOT, and `claude` as the command.
    let live = v2_session_map::lookup_by_agent_name(workspace_id)
        .expect("recovered canonical session must be registered");
    assert_eq!(
        live.program.as_deref(),
        Some("claude"),
        "recovered pinned chat must run `claude`"
    );
    let resume_idx = live
        .args
        .iter()
        .position(|a| a == "--resume")
        .expect("recovered argv must carry --resume");
    assert_eq!(
        live.args.get(resume_idx + 1).map(String::as_str),
        Some(prior),
        "restart-recovery must resume the SSOT id, got argv: {:?}",
        live.args
    );

    v2_session_map::clear_for_tests();
}

/// Slice 3b — restart-recovery honors the RECOVERED HARNESS: a pinned
/// chat whose canonical session is GROK (harness='grok', grok
/// conversation on disk) recovers as `grok --resume <sid>` through the
/// resolver, not 3a's degraded bare-claude spawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_recovery_pinned_grok_harness_recovers_grok_grammar() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("recover-grok");
    let _shim = install_agent_shim("grok");

    let workspace_id = "pinned-recover-grok-ws";
    let project = setup_project(workspace_id, "recover-grok");
    let project_path = project.to_string_lossy().into_owned();

    // Prior GROK conversation: on-disk summary.json + SSOT row whose
    // harness names grok. No workspace_tab_sessions row (Phase 3).
    let prior = "01920000-cccc-7000-8000-000000000abc";
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
        let dir = home
            .join(".grok")
            .join("sessions")
            .join("%2Ffixture")
            .join(prior);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("summary.json"),
            serde_json::json!({
                "info": { "id": prior, "cwd": project_path },
                "last_active_at": "2026-07-03T10:00:00Z",
            })
            .to_string(),
        )
        .unwrap();
    }
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let row_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO workspace_sessions (id, project_id, session_id, harness, owner, status, created_at) \
             VALUES (?1, ?2, ?3, 'grok', 'user', 'running', unixepoch()) \
             ON CONFLICT(project_id) DO UPDATE SET session_id = ?3, harness = 'grok'",
            rusqlite::params![row_id, workspace_id, prior],
        )
        .unwrap();
    }

    let body = serde_json::json!({
        "agent_name": workspace_id,
        "cwd": project_path,
        // command intentionally absent → recovery branch fires.
    })
    .to_string();
    let resp = k2_daemon::v2_spawn::handle_v2_spawn(body.as_bytes());
    assert_eq!(
        resp.status, "200 OK",
        "recovery spawn must succeed, got: {} / {}",
        resp.status, resp.body
    );

    let live = v2_session_map::lookup_by_agent_name(workspace_id)
        .expect("recovered canonical session must be registered");
    assert_eq!(
        live.program.as_deref(),
        Some("grok"),
        "the recovered HARNESS picks the binary — grok, not claude; argv={:?}",
        live.args
    );
    let resume_idx = live
        .args
        .iter()
        .position(|a| a == "--resume")
        .unwrap_or_else(|| panic!("grok recovery must resume flag-style: {:?}", live.args));
    assert_eq!(
        live.args.get(resume_idx + 1).map(String::as_str),
        Some(prior),
        "recovery must resume the SSOT grok id, got argv: {:?}",
        live.args
    );
    assert!(
        !live
            .args
            .iter()
            .any(|a| a == "--dangerously-skip-permissions"),
        "claude-only flag must not leak into a grok recovery: {:?}",
        live.args
    );

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// Issue B (daemon-multi-client-arbitration §6) — EXPLICIT SELECTION WINS.
//
// The dropdown switch persists the pick (set-chat-session) then ensures
// with explicit_selection=true. The resolver must honor the saved id
// directly and SKIP the GH#24 converge fallback — an explicit pick can
// never be silently reverted to the newest on-disk session.
//
// This is the core regression lock for the no-op bug: B is picked but its
// `.jsonl` is NOT on disk (path/slug divergence) while a NEWER session A
// exists. On the AUTO path the converge fallback would clobber B → A
// (that's the reproduced no-op). On the EXPLICIT path it must NOT.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_selection_of_on_disk_session_resumes_it_no_converge() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("explicit-ok");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-explicit-ok-ws";
    let project = setup_project(workspace_id, "explicit-ok");
    let project_path = project.to_string_lossy().into_owned();

    // Two real on-disk sessions: B (older, the user's pick) and A (newest).
    let session_b = "bbbbbbbb-0000-0000-0000-000000000000";
    let session_a = "aaaaaaaa-1111-1111-1111-111111111111";
    write_on_disk_session(&project_path, session_b);
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_on_disk_session(&project_path, session_a);

    // Currently pinned to A (newest); the dropdown switch persists B.
    set_saved_session_id(workspace_id, session_a);
    set_saved_session_id(workspace_id, session_b); // = the set-chat-session call

    // Explicit ensure (force_respawn + explicit_selection).
    let out = ensure_pinned_chat(&project_path, true, true).expect("explicit ensure");

    assert_eq!(
        out.claude_session_id, session_b,
        "explicit pick of B must resume B, not the newest A (converge skipped)"
    );
    assert!(
        out.resumed_existing,
        "B is on disk → --resume, resumed_existing=true"
    );
    assert!(
        out.args.iter().any(|a| a == "--resume") && out.args.iter().any(|a| a == session_b),
        "argv must carry --resume <B>, got: {:?}",
        out.args
    );
    assert!(
        !out.args.iter().any(|a| a == session_a),
        "argv must NOT carry A, got: {:?}",
        out.args
    );

    // The SSOT was NOT clobbered back to A by a converge fallback.
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(session_b),
        "workspace_sessions.session_id must stay B after an explicit switch"
    );

    v2_session_map::clear_for_tests();
}

// Rosson: dropdown pick of older B must survive deferred adopt (~5s) AND
// a subsequent refresh ensure (force, not explicit). Simulate the deferred
// adopt thread synchronously — no sleep.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_dropdown_pick_survives_adopt_and_refresh() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("explicit-adopt-refresh");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-explicit-adopt-refresh-ws";
    let project = setup_project(workspace_id, "explicit-adopt-refresh");
    let project_path = project.to_string_lossy().into_owned();

    // Two real on-disk sessions: B (older pick) and A (newest).
    let session_b = "bbbbbbbb-0000-0000-0000-00000000000b";
    let session_a = "aaaaaaaa-1111-1111-1111-11111111111a";
    write_on_disk_session(&project_path, session_b);
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_on_disk_session(&project_path, session_a);

    // Dropdown path: was A, user picks B via set-chat-session.
    set_saved_session_id(workspace_id, session_a);
    set_saved_session_id(workspace_id, session_b);

    // Explicit ensure (force_respawn + explicit_selection) — like the
    // renderer after setChatSession.
    let out = ensure_pinned_chat(&project_path, true, true).expect("explicit ensure");
    assert_eq!(
        out.claude_session_id, session_b,
        "explicit pick of B must resume B"
    );
    assert!(out.resumed_existing);
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(session_b),
        "SSOT must be B after explicit ensure"
    );

    // Simulate what the 5s deferred adopt thread would do (synchronously).
    // Pre-fix this stamped A over B; post-fix it must keep B.
    let adopted =
        k2_core::workspace::provider_resume::adopt_discovered_session("claude", &project_path);
    assert_eq!(
        adopted.as_deref(),
        Some(session_b),
        "adopt must keep live SSOT B, not stamp newest A"
    );
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(session_b),
        "SSOT must still be B after deferred adopt"
    );

    // Refresh / relaunch path: force_respawn, NOT explicit_selection.
    // Must still resume B (SSOT survives).
    v2_session_map::clear_for_tests();
    let refresh = ensure_pinned_chat(&project_path, true, false).expect("refresh ensure");
    assert_eq!(
        refresh.claude_session_id, session_b,
        "refresh must resume B (the saved pick), not newest A"
    );
    assert!(refresh.resumed_existing, "B is on disk → resume path");
    assert!(
        refresh.args.iter().any(|a| a == "--resume") && refresh.args.iter().any(|a| a == session_b),
        "refresh argv must carry --resume <B>, got: {:?}",
        refresh.args
    );
    assert!(
        !refresh.args.iter().any(|a| a == session_a),
        "refresh argv must NOT carry A, got: {:?}",
        refresh.args
    );
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(session_b),
        "SSOT must remain B after refresh ensure"
    );

    v2_session_map::clear_for_tests();
}

// AUTO path keeps the GH#24 converge fallback: a stale saved id whose
// JSONL is gone, NO explicit gesture → resume the newest on-disk session.
// This is the regression lock that explicit-selection must not break.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_path_still_converges_when_saved_id_missing() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("auto-converge");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-auto-converge-ws";
    let project = setup_project(workspace_id, "auto-converge");
    let project_path = project.to_string_lossy().into_owned();

    // Saved id B is STALE (not on disk); a real session A is on disk.
    let stale_b = "bbbbbbbb-0000-0000-0000-000000000000";
    let real_a = "aaaaaaaa-1111-1111-1111-111111111111";
    write_on_disk_session(&project_path, real_a);
    set_saved_session_id(workspace_id, stale_b);
    // A pre-allocated id that never ran: only such a pin may converge.
    k2_core::workspace::resume_chat::note_unstarted_pin(workspace_id, stale_b);

    // AUTO path: explicit_selection=false (a cold mount / refresh).
    let out = ensure_pinned_chat(&project_path, false, false).expect("auto ensure");

    assert_eq!(
        out.claude_session_id, real_a,
        "auto path must converge to the newest on-disk session (GH#24)"
    );
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(real_a),
        "auto path persists the converged id (GH#24 convergence)"
    );

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// Slice 3 (agent de-generalization) — the pinned chat speaks the
// workspace default agent's dialect end to end. A workspace whose
// `projects.default_agent` is a GROK preset must:
//   - spawn `grok` (not claude) with its preset args,
//   - premint via grok's `--session-id <uuid>` (new-sessions-only flag
//     per the storage study) with NO claude flags,
//   - stamp workspace_sessions.harness = 'grok' (load-bearing: the
//     next resolve picks the grok adapter from it),
//   - and hold a STABLE session id across reused ensures.
// ─────────────────────────────────────────────────────────────────────

/// Read `workspace_sessions.harness` for a workspace.
// A saved id that was a real conversation is never swapped for the
// newest one: ensure refuses loudly and the record stays (the old
// repin to a stale fork).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn auto_path_refuses_a_missing_main_chat_and_keeps_the_pin() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("auto-missing-main");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-auto-missing-ws";
    let project = setup_project(workspace_id, "auto-missing-main");
    let project_path = project.to_string_lossy().into_owned();

    let main = "cccccccc-0000-0000-0000-000000000000";
    write_on_disk_session(&project_path, "aaaaaaaa-1111-1111-1111-111111111111");
    set_saved_session_id(workspace_id, main);

    let err = ensure_pinned_chat(&project_path, false, false).expect_err("must stop");
    assert!(err.starts_with("main_chat_missing"), "{err}");
    assert!(err.contains(main), "{err}");
    assert_eq!(saved_session_id(workspace_id).as_deref(), Some(main), "the pin is kept");
    assert!(
        v2_session_map::lookup_by_agent_name(workspace_id).is_none(),
        "nothing was spawned under the main chat's key"
    );
}

fn saved_harness(workspace_id: &str) -> Option<String> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::db::schema::WorkspaceSession::get(&conn, workspace_id)
        .unwrap()
        .map(|row| row.harness)
}

/// Install a shim for an arbitrary agent binary (same cat-exec shape as
/// the claude shim).
fn install_agent_shim(binary: &str) -> PathBuf {
    let shim_dir = std::env::temp_dir().join(format!(
        "k2-pinned-chat-shim-{}-{}-{}",
        binary,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&shim_dir).unwrap();
    let shim = shim_dir.join(binary);
    k2_core::test_env::write_executable(&shim, "#!/bin/sh\nexec cat\n");
    let prev = std::env::var("PATH").unwrap_or_default();
    std::env::set_var("PATH", k2_core::test_env::path_list_prepend(&shim_dir, &prev));
    register_shim_dir(&shim_dir);
    shim_dir
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_grok_default_premints_grok_grammar_and_harness() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("grok-e2e");
    let _shim = install_agent_shim("grok");

    let workspace_id = "pinned-grok-e2e-ws";
    let project = setup_project(workspace_id, "grok-e2e");
    let project_path = project.to_string_lossy().into_owned();

    // Workspace default agent = a grok preset (seeded-builtin shape).
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let preset_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             VALUES (?1, 'grok-e2e', 'grok --always-approve', '', 1, 970, 0)",
            rusqlite::params![preset_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE projects SET default_agent = ?1 WHERE id = ?2",
            rusqlite::params![preset_id, workspace_id],
        )
        .unwrap();
    }

    let out = ensure_pinned_chat(&project_path, false, false)
        .expect("ensure must succeed for a grok-default workspace");

    assert_eq!(
        out.command, "grok",
        "must spawn the workspace default agent"
    );
    assert_eq!(out.provider, "grok");
    assert!(
        !out.pending_session_discovery,
        "grok premints — no post-hoc discovery needed"
    );
    assert!(!out.claude_session_id.is_empty(), "premint id must be set");
    assert_eq!(
        out.args,
        vec![
            "--always-approve".to_string(),
            "--session-id".to_string(),
            out.claude_session_id.clone()
        ],
        "grok argv = preset args + grok premint grammar, NO claude flags"
    );
    assert!(
        !out.args
            .iter()
            .any(|a| a == "--dangerously-skip-permissions"),
        "--dangerously-skip-permissions is claude-only"
    );

    // harness is load-bearing truth now.
    assert_eq!(
        saved_harness(workspace_id).as_deref(),
        Some("grok"),
        "workspace_sessions.harness must record the ACTUAL provider"
    );
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(out.claude_session_id.as_str()),
        "premint id persisted BEFORE spawn (SSOT contract)"
    );

    // A real grok writes its session dir live within seconds; the cat
    // shim doesn't, so seed the on-disk summary for the preminted id —
    // the second ensure must then RESUME it via the grok adapter's
    // exists-check (stable identity, GH#24 shape in grok flavor).
    {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap();
        let dir = home
            .join(".grok")
            .join("sessions")
            .join("%2Ffixture")
            .join(&out.claude_session_id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("summary.json"),
            serde_json::json!({
                "info": { "id": out.claude_session_id, "cwd": project_path },
                "last_active_at": "2026-07-03T10:00:00Z",
            })
            .to_string(),
        )
        .unwrap();
    }
    let again = ensure_pinned_chat(&project_path, false, false).expect("reused ensure");
    assert!(again.reused);
    assert_eq!(
        again.claude_session_id, out.claude_session_id,
        "identity must be stable across reused ensures once the session is on disk"
    );
    assert!(again.resumed_existing, "on-disk grok session → resume path");
    assert_eq!(again.provider, "grok");

    v2_session_map::clear_for_tests();
}

// Slice 3 — a self-minting provider (pi) spawns BARE with
// pendingSessionDiscovery=true and stamps harness up front; the id is
// adopted post-hoc by provider_resume::defer_adopt_discovered_session
// (its stamping core is covered by k2-core unit tests — the 5s probe
// window is too slow to block an integration test on).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_pinned_chat_pi_default_spawns_bare_with_pending_discovery() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("pi-e2e");
    let _shim = install_agent_shim("pi");

    let workspace_id = "pinned-pi-e2e-ws";
    let project = setup_project(workspace_id, "pi-e2e");
    let project_path = project.to_string_lossy().into_owned();

    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let preset_id = uuid::Uuid::new_v4().to_string();
        conn.execute(
            "INSERT INTO agent_presets (id, label, command, icon, enabled, sort_order, is_built_in) \
             VALUES (?1, 'pi-e2e', 'pi', '', 1, 971, 0)",
            rusqlite::params![preset_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE projects SET default_agent = ?1 WHERE id = ?2",
            rusqlite::params![preset_id, workspace_id],
        )
        .unwrap();
    }

    let out = ensure_pinned_chat(&project_path, false, false)
        .expect("ensure must succeed for a pi-default workspace");

    assert_eq!(out.command, "pi");
    assert_eq!(out.provider, "pi");
    assert!(
        out.pending_session_discovery,
        "pi mints its own ids — the caller is told to adopt post-hoc"
    );
    assert!(
        out.args.is_empty(),
        "pi spawns bare — no invented flags, got: {:?}",
        out.args
    );
    assert!(out.claude_session_id.is_empty(), "no premint id for pi");
    assert_eq!(
        saved_harness(workspace_id).as_deref(),
        Some("pi"),
        "harness stamped up front so the post-hoc adopt + next resolve know the provider"
    );
    assert_eq!(
        saved_session_id(workspace_id),
        None,
        "session_id stays NULL until the on-disk id is adopted"
    );

    v2_session_map::clear_for_tests();
}

// Slice 3 — set-chat-session carries an OPTIONAL provider param that
// persists harness alongside session_id; omitting it keeps the
// existing harness (backward compat — the renderer only starts sending
// it in Slice 4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn set_chat_session_route_persists_optional_provider() {
    let _g = lock();
    init_for_tests();

    let workspace_id = "pinned-set-provider-ws";
    let project = setup_project(workspace_id, "set-provider");
    let project_path = project.to_string_lossy().into_owned();
    set_saved_session_id(workspace_id, "old-id"); // row exists, harness 'claude'

    let call = |session_id: &str, provider: Option<&str>| {
        let mut params = std::collections::HashMap::new();
        params.insert("project".to_string(), project_path.clone());
        params.insert("session_id".to_string(), session_id.to_string());
        if let Some(p) = provider {
            params.insert("provider".to_string(), p.to_string());
        }
        k2_daemon::workspace_routes::dispatch("/cli/workspace/set-chat-session", &params)
            .expect("route handled")
    };

    // With provider: harness follows the pick.
    let resp = call("grok-session-1", Some("grok"));
    assert_eq!(resp.status, "200 OK", "body: {}", resp.body);
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some("grok-session-1")
    );
    assert_eq!(saved_harness(workspace_id).as_deref(), Some("grok"));

    // Without provider: session id updates, harness is KEPT.
    let resp = call("grok-session-2", None);
    assert_eq!(resp.status, "200 OK", "body: {}", resp.body);
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some("grok-session-2")
    );
    assert_eq!(
        saved_harness(workspace_id).as_deref(),
        Some("grok"),
        "missing provider must not clobber the stored harness"
    );
}

// Explicit pick of a session whose `.jsonl` is GENUINELY gone → the
// resolver returns an Err (surfaced as a toast), and must NOT silently
// swap to a different session OR clobber the saved id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_selection_of_missing_session_errors_no_silent_swap() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("explicit-missing");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-explicit-missing-ws";
    let project = setup_project(workspace_id, "explicit-missing");
    let project_path = project.to_string_lossy().into_owned();

    // Picked B is NOT on disk; a newer A IS — exactly the converge trap.
    let missing_b = "bbbbbbbb-0000-0000-0000-000000000000";
    let real_a = "aaaaaaaa-1111-1111-1111-111111111111";
    write_on_disk_session(&project_path, real_a);
    set_saved_session_id(workspace_id, missing_b); // the explicit pick

    let result = ensure_pinned_chat(&project_path, true, true);
    assert!(
        result.is_err(),
        "explicit pick of a gone session must error, not silently swap"
    );
    let err = result.unwrap_err();
    assert!(
        err.contains(missing_b) && err.contains("no conversation on disk"),
        "error must name the missing session, got: {err}"
    );

    // The saved id must NOT have been clobbered to A.
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(missing_b),
        "explicit-missing must NOT rewrite the SSOT to a different session"
    );

    v2_session_map::clear_for_tests();
}

/// Plant a login-shell PTY (`program: None`) under `agent_name`. Used to
/// reproduce the post-update pinned-chat occupant: empty v2/spawn won
/// the canonical slot with `$SHELL`.
fn plant_login_shell(agent_name: &str, cwd: &PathBuf) -> Arc<DaemonPtySession> {
    let cfg = DaemonPtyConfig {
        cols: 80,
        rows: 24,
        cwd: Some(cwd.clone()),
        program: None,
        ..DaemonPtyConfig::default()
    };
    let session = DaemonPtySession::spawn(cfg).expect("spawn login-shell PTY");
    v2_session_map::register(agent_name.to_string(), Arc::clone(&session));
    session
}

fn program_basename(program: Option<&str>) -> Option<&str> {
    program.map(|p| {
        std::path::Path::new(p)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(p)
    })
}

// ─────────────────────────────────────────────────────────────────────
// R9 / R21 — post-update selected Chat must not come back as a shell.
// ─────────────────────────────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_command_canonical_v2_spawn_does_not_mint_shell() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("empty-canonical");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-empty-canonical-ws";
    let project = setup_project(workspace_id, "empty-canonical");
    let project_path = project.to_string_lossy().into_owned();

    let body = serde_json::json!({
        "agent_name": workspace_id,
        "cwd": project_path,
        // command intentionally absent — the renderer attach shape.
    })
    .to_string();
    let resp = k2_daemon::v2_spawn::handle_v2_spawn(body.as_bytes());
    assert_eq!(
        resp.status, "200 OK",
        "canonical empty-command spawn must resume-spawn, not 409, got: {} / {}",
        resp.status, resp.body
    );

    let live = v2_session_map::lookup_by_agent_name(workspace_id)
        .expect("canonical key must be occupied after empty v2/spawn");
    assert_eq!(
        program_basename(live.program.as_deref()),
        Some("claude"),
        "live program must be the resolved harness, not a login shell; program={:?} argv={:?}",
        live.program,
        live.args
    );
    assert!(
        live.program.is_some(),
        "program: None is the login shell — must not occupy the canonical key"
    );

    v2_session_map::clear_for_tests();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn planted_shell_on_canonical_key_is_not_reused_by_ensure() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("planted-shell");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-planted-shell-ws";
    let project = setup_project(workspace_id, "planted-shell");
    let project_path = project.to_string_lossy().into_owned();

    let planted = plant_login_shell(workspace_id, &project);
    let planted_id = planted.session_id.to_string();
    assert!(
        planted.program.is_none(),
        "fixture must be a login shell (program: None)"
    );
    assert!(
        planted.is_child_alive(),
        "planted shell child must be alive before ensure"
    );

    let out = ensure_pinned_chat(&project_path, false, false)
        .expect("ensure(false) must kill the shell and resume-spawn");
    assert_ne!(
        out.session_id, planted_id,
        "ensure(false) must not reuse the planted shell session id"
    );
    assert!(
        !out.reused,
        "ensure(false) against a shell occupant must spawn the harness, not reuse"
    );
    assert_eq!(out.command, "claude");

    let live = v2_session_map::lookup_by_agent_name(workspace_id)
        .expect("canonical key must hold the resume PTY");
    assert_eq!(live.session_id.to_string(), out.session_id);
    assert_eq!(
        program_basename(live.program.as_deref()),
        Some("claude"),
        "live program must be the harness after mismatch-kill; program={:?}",
        live.program
    );
    assert!(
        !planted.is_child_alive(),
        "planted shell child must be gone after mismatch-kill"
    );

    v2_session_map::clear_for_tests();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_command_v2_spawn_evicts_planted_canonical_shell() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("v2-evict-shell");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-v2-evict-shell-ws";
    let project = setup_project(workspace_id, "v2-evict-shell");
    let project_path = project.to_string_lossy().into_owned();

    let planted = plant_login_shell(workspace_id, &project);
    let planted_id = planted.session_id.to_string();

    let body = serde_json::json!({
        "agent_name": workspace_id,
        "cwd": project_path,
    })
    .to_string();
    let resp = k2_daemon::v2_spawn::handle_v2_spawn(body.as_bytes());
    assert_eq!(
        resp.status, "200 OK",
        "empty canonical spawn must resume-spawn over a planted shell, got: {} / {}",
        resp.status, resp.body
    );
    let parsed: serde_json::Value = serde_json::from_str(&resp.body).expect("spawn response json");
    let new_id = parsed["sessionId"].as_str().expect("sessionId string");
    assert_ne!(
        new_id, planted_id,
        "v2/spawn must not reuse the planted shell"
    );

    let live = v2_session_map::lookup_by_agent_name(workspace_id).expect("canonical key occupied");
    assert_eq!(
        program_basename(live.program.as_deref()),
        Some("claude"),
        "live program must be the harness; program={:?}",
        live.program
    );
    assert!(
        !planted.is_child_alive(),
        "planted shell must be killed on program mismatch"
    );

    v2_session_map::clear_for_tests();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tab_empty_spawn_stays_a_shell_and_does_not_steal_project_id() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _shim = install_claude_shim();

    let workspace_id = "pinned-tab-shell-ws";
    let project = setup_project(workspace_id, "tab-shell");
    let project_path = project.to_string_lossy().into_owned();

    let tab_key = "tab-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let body = serde_json::json!({
        "agent_name": tab_key,
        "cwd": project_path,
    })
    .to_string();
    let resp = k2_daemon::v2_spawn::handle_v2_spawn(body.as_bytes());
    assert_eq!(
        resp.status, "200 OK",
        "tab-* empty spawn must still mint a shell, got: {} / {}",
        resp.status, resp.body
    );

    let tab = v2_session_map::lookup_by_agent_name(tab_key).expect("tab-* key must hold the shell");
    assert!(
        tab.program.is_none(),
        "user extra terminals stay login shells; program={:?}",
        tab.program
    );
    assert!(
        v2_session_map::lookup_by_agent_name(workspace_id).is_none(),
        "tab-* empty spawn must not steal the canonical project_id key"
    );

    v2_session_map::clear_for_tests();
}

/// Plant a harness + provider session id on a `tab-*` row, then empty-command
/// spawn: the live program must be the harness with `--resume`, not `$SHELL`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tab_empty_spawn_with_harness_row_resumes_not_shell() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _shim = install_claude_shim();

    let workspace_id = "pinned-tab-resume-ws";
    let project = setup_project(workspace_id, "tab-resume");
    let project_path = project.to_string_lossy().into_owned();

    let tab_key = "tab-aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let pane_group_id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let conversation_id = "01920000-aaaa-7000-8000-0000000000ab";
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::db::schema::WorkspaceTabSession::upsert(
            &conn,
            &k2_core::db::schema::WorkspaceTabSession {
                project_id: workspace_id.to_string(),
                pane_group_id: pane_group_id.to_string(),
                agent_name: tab_key.to_string(),
                session_id: Some(conversation_id.to_string()),
                command: Some("claude".to_string()),
                args_json: Some(
                    serde_json::to_string(&["--dangerously-skip-permissions"]).expect("args json"),
                ),
                cwd: Some(project_path.clone()),
                last_seen_at: 0,
                pinned_cols: None,
                pinned_rows: None,
                pinned_set_by: None,
            },
        )
        .expect("plant tab-* harness resume row");
    }

    let body = serde_json::json!({
        "agent_name": tab_key,
        "cwd": project_path,
    })
    .to_string();
    let resp = k2_daemon::v2_spawn::handle_v2_spawn(body.as_bytes());
    assert_eq!(
        resp.status, "200 OK",
        "tab-* empty spawn with a harness row must resume, got: {} / {}",
        resp.status, resp.body
    );

    let tab = v2_session_map::lookup_by_agent_name(tab_key)
        .expect("tab-* key must hold the resumed harness");
    assert_eq!(
        program_basename(tab.program.as_deref()),
        Some("claude"),
        "live program must be the harness, not $SHELL; program={:?} argv={:?}",
        tab.program,
        tab.args
    );
    assert!(
        tab.args
            .windows(2)
            .any(|w| w[0] == "--resume" && w[1] == conversation_id),
        "live argv must splice --resume {conversation_id}, got: {:?}",
        tab.args
    );
    assert!(
        v2_session_map::lookup_by_agent_name(workspace_id).is_none(),
        "tab-* resume spawn must not steal the canonical project_id key"
    );

    v2_session_map::clear_for_tests();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_empty_spawn_and_ensure_one_harness_pty() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("concurrent-r17");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-concurrent-r17-ws";
    let project = setup_project(workspace_id, "concurrent-r17");
    let project_path = project.to_string_lossy().into_owned();

    let body = serde_json::json!({
        "agent_name": workspace_id,
        "cwd": project_path,
    })
    .to_string();

    let spawn_body = body.clone();
    let ensure_path = project_path.clone();
    let spawn_h = tokio::task::spawn_blocking(move || {
        k2_daemon::v2_spawn::handle_v2_spawn(spawn_body.as_bytes())
    });
    let ensure_h =
        tokio::task::spawn_blocking(move || ensure_pinned_chat(&ensure_path, false, false));
    let (spawn_res, ensure_res) = tokio::join!(spawn_h, ensure_h);
    let spawn_res = spawn_res.expect("spawn task");
    let ensure_res = ensure_res.expect("ensure task");

    assert_eq!(
        spawn_res.status, "200 OK",
        "concurrent empty v2/spawn must succeed, got: {} / {}",
        spawn_res.status, spawn_res.body
    );
    let ensure = ensure_res.expect("concurrent ensure must succeed");

    let live = v2_session_map::lookup_by_agent_name(workspace_id).expect("canonical key occupied");
    assert_eq!(
        program_basename(live.program.as_deref()),
        Some("claude"),
        "final occupant must be the harness, not a shell; program={:?} argv={:?}",
        live.program,
        live.args
    );
    assert_eq!(
        live.session_id.to_string(),
        ensure.session_id,
        "ensure must settle on the single resume PTY"
    );
    let count = v2_session_map::snapshot()
        .into_iter()
        .filter(|(k, _)| k == workspace_id)
        .count();
    assert_eq!(
        count, 1,
        "exactly one canonical entry after concurrent spawn+ensure"
    );

    v2_session_map::clear_for_tests();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ensure_fresh_provider_does_not_resume_source_transcript() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _home = HomeGuard::new("fresh-provider");
    let _shim = install_claude_shim();

    let workspace_id = "pinned-fresh-provider-ws";
    let project = setup_project(workspace_id, "fresh-provider");
    let project_path = project.to_string_lossy().into_owned();
    let source = "bbbbbbbb-cccc-dddd-eeee-ffffffffffff";
    write_on_disk_session(&project_path, source);
    set_saved_session_id(workspace_id, source);

    let out = k2_daemon::pinned_chat::ensure_pinned_chat_fresh(&project_path, "claude")
        .expect("fresh ensure");

    assert!(out.fresh_spawn, "fresh mode must mark freshSpawn");
    assert!(!out.resumed_existing);
    assert!(!out.reused);
    assert_eq!(out.command, "claude");
    assert_eq!(out.provider, "claude");
    assert_ne!(out.claude_session_id, source);
    assert!(!out.claude_session_id.is_empty());
    assert_eq!(
        out.args,
        vec![
            "--dangerously-skip-permissions".to_string(),
            "--session-id".to_string(),
            out.claude_session_id.clone(),
        ]
    );
    for arg in &out.args {
        assert_ne!(arg, source);
        assert_ne!(arg, "--resume");
        assert_ne!(arg, "resume");
        assert_ne!(arg, "--fork-session");
    }
    assert_eq!(
        saved_session_id(workspace_id).as_deref(),
        Some(out.claude_session_id.as_str()),
        "premint id is persisted; the source id is not"
    );

    let live = v2_session_map::lookup_by_agent_name(workspace_id)
        .expect("fresh spawn registers the canonical session");
    // Spawn may append the cell system prompt after the resolver argv.
    assert!(
        live.args.windows(3).any(|w| {
            w[0] == "--dangerously-skip-permissions"
                && w[1] == "--session-id"
                && w[2] == out.claude_session_id
        }),
        "live argv must premint, got {:?}",
        live.args
    );
    assert!(!live.args.iter().any(|arg| {
        arg == source || arg == "--resume" || arg == "resume" || arg == "--fork-session"
    }));

    v2_session_map::clear_for_tests();
}

// ─────────────────────────────────────────────────────────────────────
// 0.46.20: a person's restart (`k2 agent restart`: the HTTP door's
// forceRespawn) is a need, so the Active reaper doesn't close the
// restarted agent in a workspace that had aged out of the Active set.
// ─────────────────────────────────────────────────────────────────────

/// Age the workspace out of the Active set: no pin, last interaction
/// eight days ago.
fn age_out(workspace_id: &str) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    conn.execute(
        "UPDATE projects SET manually_active = 0, last_interaction_at = unixepoch() - 8 * 24 * 3600 WHERE id = ?1",
        rusqlite::params![workspace_id],
    )
    .unwrap();
}

/// The reaper's gate: is the workspace in the canonical Active set (the
/// window or a pin) now? Outside it, a live canonical chat is armed and
/// closed after the grace.
fn in_active_set(workspace_id: &str) -> bool {
    let window = k2_core::app_settings::load().active_window_hours;
    assert!(window < 8 * 24, "the test ages a workspace out by 8 days; the window is {window} h");
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let rows = k2_core::projects_ops::active_project_rows().expect("active rows");
    k2_core::active::is_in_active_set(now_ms, &rows, window, workspace_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_s_restart_in_an_aged_out_workspace_is_a_need() {
    let _g = lock();
    init_for_tests();
    v2_session_map::clear_for_tests();
    let _shim = install_claude_shim();

    let workspace_id = "pinned-restart-need-ws";
    let project = setup_project(workspace_id, "restart-need");
    let project_path = project.to_string_lossy().into_owned();
    ensure_pinned_chat(&project_path, false, false).expect("first ensure");

    // Control: the respawn itself (the inner path, no door) leaves an
    // aged-out workspace aged out, so the reaper would close it.
    age_out(workspace_id);
    assert!(!in_active_set(workspace_id), "aged out before the restart");
    ensure_pinned_chat(&project_path, true, false).expect("inner force respawn");
    assert!(!in_active_set(workspace_id), "the inner respawn records no need (the bug the door fixes)");

    // A person's `k2 agent restart`: the HTTP door, forceRespawn.
    age_out(workspace_id);
    let body = serde_json::json!({ "project": project_path, "forceRespawn": true }).to_string();
    let r = k2_daemon::pinned_chat::handle_ensure_pinned_chat_gated(body.as_bytes(), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(in_active_set(workspace_id), "a person's restart is a need: back in the Active set, the reaper spares it");
    assert!(v2_session_map::lookup_by_agent_name(workspace_id).is_some(), "the restarted chat is live");

    // A plain ensure (no forceRespawn) is not a restart and records none.
    age_out(workspace_id);
    let plain = serde_json::json!({ "project": project_path }).to_string();
    let r = k2_daemon::pinned_chat::handle_ensure_pinned_chat_gated(plain.as_bytes(), None);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(!in_active_set(workspace_id), "a plain ensure is not a need");

    v2_session_map::clear_for_tests();
}
