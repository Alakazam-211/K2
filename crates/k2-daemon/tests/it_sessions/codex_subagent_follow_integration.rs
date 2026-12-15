//! A hook-less Codex tab and Codex's own subagents.
//!
//! A Codex agent can start its own parallel subagents. Each one writes a
//! rollout of its own in the same `sessions/Y/M/D` folder, with the tab's
//! cwd, and newer than the agent's. While K2 watches a Thread line it
//! typed in, the tab's follower looks for a newer rollout (Codex `/new`
//! sends no hook): it must never move the tab onto a subagent's rollout,
//! and it must still follow a real `/new`.
//!
//! No agent CLI runs: rollouts are synthetic files under a temp HOME.

use std::path::{Path, PathBuf};

use k2_daemon::activity_transcript::{self, ConversationSource, ROLLOUT_CHECK_MS};

use super::activity_transcript_integration::{
    append, codex_day_dir, now_ms, register, seed_project, stamps, tab_session_id, tmp_dir, Env, STAMPED_TURN,
};

/// A Codex sidecar tab's row (`tab-<pane>` running `codex`).
fn seed_codex_tab_row(project_id: &str, pane_group_id: &str, cwd: &Path) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    let row = k2_core::db::schema::WorkspaceTabSession {
        project_id: project_id.to_string(),
        pane_group_id: pane_group_id.to_string(),
        agent_name: format!("tab-{pane_group_id}"),
        session_id: None,
        command: Some("codex".into()),
        args_json: None,
        cwd: Some(cwd.to_string_lossy().into_owned()),
        last_seen_at: 0,
        pinned_cols: None,
        pinned_rows: None,
        pinned_set_by: None,
    };
    k2_core::db::schema::WorkspaceTabSession::upsert(&conn, &row).expect("tab row");
}

/// The handle ordinal a conversation holds in the workspace, if any.
fn ordinal_of(project_id: &str, conversation: &str) -> Option<u32> {
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace_session_handles::get(&conn, project_id, conversation)
        .expect("query handle")
        .map(|r| r.ordinal)
}

/// A rollout whose `session_meta` names `source` (codex-rs `SessionSource`).
fn rollout_with_source(dir: &Path, id: &str, cwd: &Path, at_ms: i64, source: serde_json::Value) -> PathBuf {
    let path = dir.join(format!("rollout-synthetic-{id}.jsonl"));
    let ts = chrono::DateTime::from_timestamp_millis(at_ms).expect("ts").to_rfc3339();
    let header = serde_json::json!({
        "timestamp": ts,
        "type": "session_meta",
        "payload": {
            "id": id, "timestamp": ts, "cwd": cwd.to_string_lossy(),
            "originator": "codex_cli_rs", "source": source
        }
    });
    append(&path, &[&header.to_string()]);
    path
}

/// The rollout of a subagent `parent` started (`spawn_agent`).
fn subagent_rollout(dir: &Path, id: &str, parent: &str, cwd: &Path, at_ms: i64) -> PathBuf {
    let source = serde_json::json!({"subagent": {"thread_spawn": {
        "parent_thread_id": parent, "depth": 1, "agent_nickname": id, "agent_role": "worker"
    }}});
    rollout_with_source(dir, id, cwd, at_ms, source)
}

/// Run the follower over every rollout check of one delivery watch,
/// starting at `t`; returns the time after the last pass.
fn watch_passes(mut t: i64) -> i64 {
    let end = t + activity_transcript::DELIVERY_WATCH_MS + ROLLOUT_CHECK_MS;
    while t <= end {
        activity_transcript::poll_all_once(t);
        t += ROLLOUT_CHECK_MS;
    }
    t
}

/// The field report: a Thread line goes in, the agent starts two parallel
/// subagents, and the tab used to move onto the newest subagent's rollout
/// (stamped into its row, a new handle number). The tab stays on its own
/// conversation: same follower, same row, same handle, and the subagents
/// get no handle. Then a real `/new` is still followed.
#[test]
fn a_watched_codex_tab_stays_on_its_conversation_when_codex_starts_subagents() {
    let env = Env::new("subagents");
    let ws = tmp_dir("ws-subagents");
    let pid = format!("act3-sub-{}", uuid::Uuid::new_v4());
    seed_project(&pid, &ws);
    seed_codex_tab_row(&pid, "codex-sub", &ws);
    let sid = uuid::Uuid::new_v4().to_string();
    register(&sid, "tab-codex-sub", "codex", &ws);

    let day = codex_day_dir(&env.home);
    let parent = "conv-codex-parent";
    let parent_log = rollout_with_source(&day, parent, &ws, now_ms(), serde_json::json!("cli"));
    activity_transcript::poll_all_once(now_ms());
    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some((parent.to_string(), ConversationSource::Adopted))
    );
    assert_eq!(tab_session_id(&pid, "codex-sub").as_deref(), Some(parent), "the adoption is stamped");
    let parent_ordinal = ordinal_of(&pid, parent).expect("the parent has a handle");

    // A Thread line goes in; Codex starts two subagents of its own.
    let mut rx = activity_transcript::subscribe();
    activity_transcript::note_delivery(&sid);
    append(&parent_log, STAMPED_TURN);
    let at = now_ms();
    let children = ["conv-codex-child-1", "conv-codex-child-2"];
    subagent_rollout(&day, children[0], parent, &ws, at + 500);
    subagent_rollout(&day, children[1], parent, &ws, at + 600);
    let t = watch_passes(now_ms());

    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some((parent.to_string(), ConversationSource::Adopted)),
        "the tab stays on its own conversation"
    );
    assert_eq!(tab_session_id(&pid, "codex-sub").as_deref(), Some(parent), "the row is not re-stamped");
    assert_eq!(ordinal_of(&pid, parent), Some(parent_ordinal), "the tab keeps its handle");
    for child in children {
        assert_eq!(ordinal_of(&pid, child), None, "a subagent gets no handle: {child}");
        // The passport re-check never moves the tab onto a subagent either.
        assert!(!activity_transcript::recheck_for(&sid, child), "re-check moved the tab to {child}");
    }
    assert_eq!(activity_transcript::conversation_of(&sid).map(|c| c.0).as_deref(), Some(parent));
    assert_eq!(stamps(&mut rx, &sid), vec!["sales".to_string()], "the parent's turn was read");

    // A real `/new`: a newer rollout that is not a subagent's is followed.
    let fresh = "conv-codex-fresh";
    let fresh_log = rollout_with_source(&day, fresh, &ws, now_ms() + 1_000, serde_json::json!("cli"));
    activity_transcript::note_delivery(&sid);
    append(&fresh_log, STAMPED_TURN);
    watch_passes(t);
    assert_eq!(
        activity_transcript::conversation_of(&sid),
        Some((fresh.to_string(), ConversationSource::Adopted)),
        "a real /new is still followed"
    );
    assert_eq!(tab_session_id(&pid, "codex-sub").as_deref(), Some(fresh));
    k2_daemon::activity_store::unregister(&sid);
}
