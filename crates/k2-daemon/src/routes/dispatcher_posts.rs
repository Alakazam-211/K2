//! Helpers moved out of `dispatcher.rs` unchanged (0.46.20, the file's
//! line ceiling): the orphan sweep, the CLI install and the Connect
//! host-awareness POST table.

/// Phase 2 Unit 7c — orphan top-tier agent sweep. Inlined handler
/// (instead of a routes module) because the body is two lines of
/// JSON parse + a direct call into `k2_core::workspace::migrations`
/// (canonical post-Phase-2.5d path; was `agents::workspace`).
/// Returns `{"success":true,"archived":["<name>", ...]}`.
pub(super) fn handle_archive_orphans(body: &[u8]) -> crate::cli::CliResponse {
    #[derive(serde::Deserialize)]
    struct Req {
        project_path: String,
    }
    let req: Req = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => return crate::cli::CliResponse::bad_request(format!("invalid body: {e}")),
    };
    let archived = k2_core::workspace::migrations::archive_orphan_top_tier_agents(
        &req.project_path,
    );
    crate::cli::CliResponse::ok_json(
        serde_json::json!({ "success": true, "archived": archived }).to_string(),
    )
}

/// POST /cli/agents/ensure-cli — install one missing CLI basename.
/// Unknown programs are 400 and do not start a shell. The command is
/// [`k2_core::terminal::ensure_cli::fixed_install_command`], not a
/// field on the request.
pub(super) fn handle_ensure_cli(body: &[u8]) -> crate::cli::CliResponse {
    #[derive(serde::Deserialize)]
    struct Req {
        program: String,
    }
    let req: Req = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => {
            return crate::cli::CliResponse::bad_request(format!("invalid body: {e}"));
        }
    };
    let program = req.program.trim();
    if k2_core::terminal::ensure_cli::fixed_install_command(program).is_none() {
        return crate::cli::CliResponse::bad_request(format!("unknown program: {program}"));
    }
    match k2_core::terminal::ensure_cli::ensure_cli(program) {
        Ok(result) => crate::cli::CliResponse::ok_json(
            serde_json::json!({ "ok": true, "installed": result.installed }).to_string(),
        ),
        Err(e) => crate::cli::CliResponse::bad_request(e),
    }
}

/// Dispatch a K2 Connect host-awareness GAP POST route to its handler.
///
/// These wrap the same `k2_core` fns the renderer used to call via
/// LOCAL Tauri `invoke()` — exposed over HTTP so the write targets
/// whichever daemon the renderer is talking to (local OR remote host).
/// Method gate is upstream (the `is_post && post_allowed` arm guard);
/// token gate is upstream too. Unknown paths 404.
///
/// `actor_is_privileged` is the dispatcher-resolved owner-or-admin bit
/// (C1 — gates relations create/delete the same way as connections
/// add/remove). Other connect-gap routes ignore it.
pub(super) fn dispatch_connect_gap_post(
    path: &str,
    body: &[u8],
    actor_is_privileged: bool,
) -> crate::cli::CliResponse {
    match path {
        // Workspace skill CRUD + canonical opt-in + harness-fanout marker.
        "/cli/skills/create" => crate::skills_routes::handle_create(body),
        "/cli/skills/remove" => crate::skills_routes::handle_remove(body),
        "/cli/skills/write-opt-in" => crate::skills_routes::handle_write_opt_in(body),
        "/cli/onboarding/set-harness-fanout-enabled" => {
            crate::skills_routes::handle_set_harness_fanout_enabled(body)
        }
        // Host-aware READ mirrors (the GAP fix): the checkbox WRITE above is
        // host-aware, but the renderer used to READ these via LOCAL Tauri
        // invoke() — so on a remote host the marker was written remotely but
        // read locally → always false. These read routes close that gap.
        "/cli/onboarding/harness-fanout-enabled" => {
            crate::skills_routes::handle_harness_fanout_enabled(body)
        }
        "/cli/onboarding/set-agents-md-generate-enabled" => {
            crate::skills_routes::handle_set_agents_md_generate_enabled(body)
        }
        "/cli/onboarding/agents-md-generate-enabled" => {
            crate::skills_routes::handle_agents_md_generate_enabled(body)
        }
        "/cli/canonical/detect-state" => {
            crate::skills_routes::handle_detect_canonical_state(body)
        }
        // Agent / session writes.
        "/cli/agents/regenerate-workspace-skill" => {
            crate::agents_routes::handle_regenerate_workspace_skill(body)
        }
        "/cli/agents/save-agent-md" => crate::agents_routes::handle_save_agent_md(body),
        "/cli/agents/disable-workspace-claude-md" => {
            crate::agents_routes::handle_disable_workspace_claude_md(body)
        }
        "/cli/agents/run-workspace-ingest" => {
            crate::agents_routes::handle_run_workspace_ingest(body)
        }
        "/cli/agents/save-session-id" => crate::agents_routes::handle_save_session_id(body),
        "/cli/session/set-surfaced" => {
            crate::agents_routes::handle_session_set_surfaced(body)
        }
        // Workspace heartbeat-sessions visibility flag.
        "/cli/heartbeat/set-show-sessions" => {
            crate::heartbeat_routes::handle_set_show_heartbeat_sessions(body)
        }
        // Workspace relations (id-based — mirrors the renderer's
        // workspace_relations_* Tauri commands 1:1). C1: gated for
        // non-privileged actors by agents_can_create_connections.
        "/cli/relations/create" => {
            crate::agents_routes::handle_relations_create(body, actor_is_privileged)
        }
        "/cli/relations/delete" => {
            crate::agents_routes::handle_relations_delete(body, actor_is_privileged)
        }
        _ => crate::cli::CliResponse::not_found(),
    }
}
