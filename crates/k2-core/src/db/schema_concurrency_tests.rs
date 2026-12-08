//! CAS and multi-connection concurrency tests for schema-level
//! operations. These tests use file-backed SQLite (via a temp
//! directory) because in-memory `:memory:` databases are not
//! shared across `Connection` handles — to actually race
//! connections we need real disk state.
//!
//! The resilience review introduced `try_acquire_running` with
//! `BEGIN IMMEDIATE` specifically to avoid a TOCTOU race between
//! two heartbeats firing at the same time. These tests PROVE the
//! claim by spawning N threads, each opening their own
//! connection, and asserting exactly one wins the acquisition.
//! Without these, "concurrency-safe" is just an assertion in the
//! doc comment.
use super::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Build a unique on-disk DB path and bootstrap it through the
/// full migration + seed sequence. Caller is responsible for
/// cleanup (directory removal after the test).
fn scratch_db() -> (PathBuf, PathBuf) {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "k2-schema-test-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let db_path = dir.join("k2so.db");
    crate::db::bootstrap_test_db_at(&db_path).expect("bootstrap");
    (dir, db_path)
}

/// A production-configured connection, with a longer busy wait. These
/// tests prove the CAS (winner counts) and that contenders queue on
/// BEGIN IMMEDIATE instead of failing at once; up to 20 serialized
/// WAL commits (an fsync each) can take longer than the production
/// 500 ms under soak load (2026-10-14: 2 of 50 loops hit
/// `database is locked` with the build box's disks busy). A real
/// regression (BUSY without waiting, a lost CAS) still fails.
fn open_conn(path: &std::path::Path) -> Connection {
    let conn = crate::db::open_with_resilience(path).expect("open connection");
    conn.busy_timeout(std::time::Duration::from_secs(30))
        .expect("busy_timeout");
    conn
}

fn make_project(conn: &Connection, project_path: &str) -> String {
    // Schema requires a projects row: workspace_sessions.project_id
    // is a FK to projects.id, and PRAGMA foreign_keys is ON.
    // Returns the generated UUID — callers pass that as the
    // project_id arg to try_acquire_running.
    let id = uuid::Uuid::new_v4().to_string();
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, path) VALUES (?1, ?2, ?3)",
        params![id, "test", project_path],
    )
    .expect("insert project");
    id
}

#[test]
fn try_acquire_running_exactly_one_winner_under_parallel_contention() {
    // 20 threads race to acquire the same workspace's session
    // lock. Exactly one must return Ok(true); all others Ok(false).
    // The pre-0.32.9 is_locked() → spawn → upsert sequence had a
    // TOCTOU here; BEGIN IMMEDIATE closes it. This test is the
    // proof.
    let (dir, db_path) = scratch_db();
    let project_id = {
        let conn = open_conn(&db_path);
        make_project(&conn, "/tmp/proj-a")
    };

    let db_path = Arc::new(db_path);
    let project = Arc::new(project_id);
    let n_threads = 20usize;

    let handles: Vec<_> = (0..n_threads)
        .map(|tid| {
            let db_path = db_path.clone();
            let project = project.clone();
            std::thread::spawn(move || -> bool {
                let conn = open_conn(&db_path);
                WorkspaceSession::try_acquire_running(
                    &conn,
                    &format!("session-{}", tid),
                    &project,
                    None,
                    "claude",
                    "manager",
                )
                .expect("try_acquire_running")
            })
        })
        .collect();

    let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners = results.iter().filter(|&&r| r).count();
    assert_eq!(
        winners, 1,
        "expected exactly 1 winner under contention, got {}: results={:?}",
        winners, results
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_running_different_workspaces_all_succeed() {
    // The CAS is per-workspace (project_id), not global. Eight
    // different workspaces, each acquired by its own thread, all
    // should win. Replaces the pre-0.37.0 "different agents same
    // project" test, which is now unreachable — the schema-level
    // UNIQUE(project_id) makes one-row-per-workspace the law.
    let (dir, db_path) = scratch_db();
    let n_workspaces = 8usize;
    let project_ids: Vec<String> = {
        let conn = open_conn(&db_path);
        (0..n_workspaces)
            .map(|i| make_project(&conn, &format!("/tmp/proj-multi-{i}")))
            .collect()
    };

    let db_path = Arc::new(db_path);
    let handles: Vec<_> = project_ids
        .into_iter()
        .enumerate()
        .map(|(i, project)| {
            let db_path = db_path.clone();
            std::thread::spawn(move || -> bool {
                let conn = open_conn(&db_path);
                WorkspaceSession::try_acquire_running(
                    &conn,
                    &format!("session-w{}", i),
                    &project,
                    None,
                    "claude",
                    "manager",
                )
                .expect("try_acquire_running")
            })
        })
        .collect();

    let results: Vec<bool> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let winners = results.iter().filter(|&&r| r).count();
    assert_eq!(winners, n_workspaces, "different workspaces should all win: {:?}", results);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_running_serializes_without_busy_errors() {
    // 5 rounds of 10 threads each. After each round the winner
    // releases the lock (status='stopped'). Next round must also
    // produce exactly one winner. Verifies that BEGIN IMMEDIATE
    // + busy_timeout doesn't surface SQLITE_BUSY as an error —
    // instead callers block on the write queue until they get
    // their turn.
    let (dir, db_path) = scratch_db();
    let project_id = {
        let conn = open_conn(&db_path);
        make_project(&conn, "/tmp/proj-c")
    };

    for round in 0..5 {
        let db_path = Arc::new(db_path.clone());
        let project = Arc::new(project_id.clone());

        let handles: Vec<_> = (0..10)
            .map(|tid| {
                let db_path = db_path.clone();
                let project = project.clone();
                std::thread::spawn(move || -> bool {
                    let conn = open_conn(&db_path);
                    WorkspaceSession::try_acquire_running(
                        &conn,
                        &format!("session-r{}-t{}", round, tid),
                        &project,
                        None,
                        "claude",
                        "manager",
                    )
                    .expect("try_acquire_running should never error, only return false")
                })
            })
            .collect();

        let winners: usize = handles
            .into_iter()
            .map(|h| h.join().unwrap() as usize)
            .sum();
        assert_eq!(winners, 1, "round {}: expected 1 winner, got {}", round, winners);

        // Release the lock so the next round has something to acquire.
        let conn = open_conn(&db_path);
        conn.execute(
            "UPDATE workspace_sessions SET status='stopped' WHERE project_id=?1",
            params![project_id],
        ).expect("release lock");
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_running_reacquires_after_release() {
    // Single-threaded correctness check: acquire → release →
    // re-acquire must all return Ok(true). Catches a regression
    // where the CAS could treat a released row as still held.
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-d");

    let first = WorkspaceSession::try_acquire_running(
        &conn, "s1", &project, None, "claude", "manager",
    )
    .unwrap();
    assert!(first, "first acquire should win");

    let second = WorkspaceSession::try_acquire_running(
        &conn, "s2", &project, None, "claude", "manager",
    )
    .unwrap();
    assert!(!second, "second acquire (already held) should lose");

    // Release (status != 'running').
    conn.execute(
        "UPDATE workspace_sessions SET status='stopped' WHERE project_id=?1",
        params![project],
    )
    .unwrap();

    let third = WorkspaceSession::try_acquire_running(
        &conn, "s3", &project, None, "claude", "manager",
    )
    .unwrap();
    assert!(third, "re-acquire after release should win");

    let _ = std::fs::remove_dir_all(&dir);
}

// ── Heartbeat lease (try_acquire_heartbeat) ──────────────────────
//
// Mirrors the WorkspaceSession CAS tests above. The pre-P5 production
// path had no concurrency control on heartbeat fires — two ticks
// overlapping (which becomes a real risk once StartInterval drops
// from 300 to 60 in P5.7) would spawn the same heartbeat twice.
// These tests prove the new CAS prevents that.

fn make_heartbeat(conn: &Connection, project_id: &str, name: &str) {
    AgentHeartbeat::insert(
        conn,
        &uuid::Uuid::new_v4().to_string(),
        project_id,
        name,
        "hourly",
        r#"{"every_seconds":3600}"#,
        ".k2so/agents/x/wakeups/test/WAKEUP.md",
        true,
    )
    .expect("insert heartbeat");
}

#[test]
fn try_acquire_heartbeat_exactly_one_winner_under_parallel_contention() {
    let (dir, db_path) = scratch_db();
    let project = {
        let conn = open_conn(&db_path);
        let project = make_project(&conn, "/tmp/proj-hb-a");
        make_heartbeat(&conn, &project, "test-hb");
        project
    };

    let db_path = Arc::new(db_path);
    let project = Arc::new(project);
    let n_threads = 20usize;

    let handles: Vec<_> = (0..n_threads)
        .map(|_| {
            let db_path = db_path.clone();
            let project = project.clone();
            std::thread::spawn(move || -> bool {
                let conn = open_conn(&db_path);
                AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
                    .expect("try_acquire_heartbeat")
            })
        })
        .collect();

    let winners: usize = handles
        .into_iter()
        .map(|h| h.join().unwrap() as usize)
        .sum();
    assert_eq!(winners, 1, "expected exactly 1 winner under contention");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_heartbeat_release_allows_reacquire() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-b");
    make_heartbeat(&conn, &project, "test-hb");

    let first = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("first acquire");
    assert!(first, "first acquire should win");

    let second = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("second acquire");
    assert!(!second, "second acquire (lease held) should lose");

    AgentHeartbeat::release_heartbeat_lease(&conn, &project, "test-hb")
        .expect("release lease");

    let third = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("third acquire");
    assert!(third, "re-acquire after release should win");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stamp_fired_and_release_clears_lease() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-c");
    make_heartbeat(&conn, &project, "test-hb");

    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("acquire");
    AgentHeartbeat::stamp_fired_and_release(&conn, &project, "test-hb")
        .expect("stamp");

    let row = AgentHeartbeat::get_by_name(&conn, &project, "test-hb")
        .expect("get")
        .expect("row exists");
    assert!(row.in_flight_started_at.is_none(), "lease should be cleared");
    assert!(row.last_fired.is_some(), "last_fired should be stamped");

    // Re-acquire works because the lease was cleared.
    let next = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "test-hb")
        .expect("re-acquire");
    assert!(next, "post-stamp re-acquire should win");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sweep_stale_leases_clears_old_in_flight_rows() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-d");
    make_heartbeat(&conn, &project, "stale-hb");
    make_heartbeat(&conn, &project, "fresh-hb");

    // Stale lease: 1 hour old.
    let stale_ts = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    conn.execute(
        "UPDATE workspace_heartbeats SET in_flight_started_at = ?1 WHERE name = 'stale-hb'",
        params![stale_ts],
    )
    .unwrap();
    // Fresh lease: just now.
    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "fresh-hb")
        .expect("acquire fresh");

    // Sweep anything older than 5 minutes.
    let cleared = AgentHeartbeat::sweep_stale_leases(&conn, 300).expect("sweep");
    assert_eq!(cleared, 1, "exactly one stale lease should be cleared");

    let stale = AgentHeartbeat::get_by_name(&conn, &project, "stale-hb")
        .unwrap()
        .unwrap();
    assert!(stale.in_flight_started_at.is_none(), "stale lease cleared");

    let fresh = AgentHeartbeat::get_by_name(&conn, &project, "fresh-hb")
        .unwrap()
        .unwrap();
    assert!(fresh.in_flight_started_at.is_some(), "fresh lease preserved");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn release_lease_if_stale_only_clears_old_lease_for_named_row() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-watchdog");
    make_heartbeat(&conn, &project, "hung-hb");
    make_heartbeat(&conn, &project, "other-hb");

    // A fresh lease must survive the conditional release (the
    // watchdog must never clobber a lease re-acquired by a later
    // fire attempt).
    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "hung-hb").expect("acquire");
    let cleared = AgentHeartbeat::release_lease_if_stale(&conn, &project, "hung-hb", 120)
        .expect("conditional release");
    assert_eq!(cleared, 0, "a fresh lease must not be force-released");

    // Age the lease past the cutoff → cleared, and only this row.
    let old = (chrono::Utc::now() - chrono::Duration::seconds(300)).to_rfc3339();
    conn.execute(
        "UPDATE workspace_heartbeats SET in_flight_started_at = ?1 WHERE name = 'hung-hb'",
        params![old],
    )
    .unwrap();
    AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "other-hb").expect("acquire other");
    let cleared = AgentHeartbeat::release_lease_if_stale(&conn, &project, "hung-hb", 120)
        .expect("conditional release");
    assert_eq!(cleared, 1, "stale lease must be force-released");
    let other = AgentHeartbeat::get_by_name(&conn, &project, "other-hb").unwrap().unwrap();
    assert!(other.in_flight_started_at.is_some(), "unrelated row's lease untouched");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn note_fire_failure_counts_and_success_resets() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-failures");
    make_heartbeat(&conn, &project, "flaky-hb");

    let retry = (chrono::Utc::now() + chrono::Duration::seconds(60)).to_rfc3339();
    let n1 = AgentHeartbeat::note_fire_failure(&conn, &project, "flaky-hb", Some(&retry))
        .expect("failure 1");
    assert_eq!(n1, 1);
    let n2 = AgentHeartbeat::note_fire_failure(&conn, &project, "flaky-hb", Some(&retry))
        .expect("failure 2");
    assert_eq!(n2, 2, "consecutive failures must accumulate");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "flaky-hb").unwrap().unwrap();
    assert_eq!(row.next_retry_at.as_deref(), Some(retry.as_str()));

    // A successful fire resets the counter + backoff window.
    AgentHeartbeat::stamp_fired_and_release(&conn, &project, "flaky-hb").expect("stamp");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "flaky-hb").unwrap().unwrap();
    assert_eq!(row.consecutive_failures, 0, "success must reset the failure counter");
    assert!(row.next_retry_at.is_none(), "success must clear the backoff window");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn auto_disable_records_reason_and_reenable_clears_state() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-disable");
    make_heartbeat(&conn, &project, "doomed-hb");
    conn.execute(
        "UPDATE workspace_heartbeats SET enabled = 1 WHERE name = 'doomed-hb'",
        [],
    )
    .unwrap();
    AgentHeartbeat::note_fire_failure(&conn, &project, "doomed-hb", None).expect("failure");

    AgentHeartbeat::auto_disable(&conn, &project, "doomed-hb", "failures")
        .expect("auto disable");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "doomed-hb").unwrap().unwrap();
    assert!(!row.enabled, "auto_disable must flip enabled off");
    assert_eq!(
        row.disabled_reason.as_deref(),
        Some("failures"),
        "auto_disable must record WHY for the UI badge",
    );

    // Manual re-enable = clean slate: reason, counter, backoff all reset.
    AgentHeartbeat::set_enabled(&conn, &project, "doomed-hb", true).expect("re-enable");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "doomed-hb").unwrap().unwrap();
    assert!(row.enabled);
    assert!(row.disabled_reason.is_none(), "re-enable must clear disabled_reason");
    assert_eq!(row.consecutive_failures, 0, "re-enable must reset the failure counter");
    assert!(row.next_retry_at.is_none(), "re-enable must clear the backoff window");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn schedule_error_set_clear_and_edit_clears() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-scherr");
    make_heartbeat(&conn, &project, "broken-hb");

    AgentHeartbeat::set_schedule_error(&conn, &project, "broken-hb", Some("bad spec"))
        .expect("set error");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "broken-hb").unwrap().unwrap();
    assert_eq!(row.schedule_error.as_deref(), Some("bad spec"));

    // Editing the schedule clears the recorded error.
    AgentHeartbeat::update_schedule(&conn, &project, "broken-hb", "daily", r#"{"time":"09:00"}"#)
        .expect("edit");
    let row = AgentHeartbeat::get_by_name(&conn, &project, "broken-hb").unwrap().unwrap();
    assert!(row.schedule_error.is_none(), "editing the schedule must clear schedule_error");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scheduler_meta_roundtrips_and_upserts() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    assert_eq!(SchedulerMeta::get(&conn, SchedulerMeta::LAST_TICK_AT), None);
    SchedulerMeta::set(&conn, SchedulerMeta::LAST_TICK_AT, "2026-07-02T10:00:00Z")
        .expect("set");
    SchedulerMeta::set(&conn, SchedulerMeta::LAST_TICK_AT, "2026-07-02T10:01:00Z")
        .expect("upsert");
    assert_eq!(
        SchedulerMeta::get(&conn, SchedulerMeta::LAST_TICK_AT).as_deref(),
        Some("2026-07-02T10:01:00Z"),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn try_acquire_heartbeat_allow_policy_skips_lease_check() {
    let (dir, db_path) = scratch_db();
    let conn = open_conn(&db_path);
    let project = make_project(&conn, "/tmp/proj-hb-e");
    make_heartbeat(&conn, &project, "allow-hb");

    // Flip policy to 'allow'.
    conn.execute(
        "UPDATE workspace_heartbeats SET concurrency_policy = 'allow' WHERE name = 'allow-hb'",
        [],
    )
    .unwrap();

    let first = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "allow-hb")
        .expect("first");
    let second = AgentHeartbeat::try_acquire_heartbeat(&conn, &project, "allow-hb")
        .expect("second");
    assert!(first && second, "allow policy permits both fires");

    let _ = std::fs::remove_dir_all(&dir);
}
