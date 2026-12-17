//! Phase 2 Unit 4 — `/cli/*` route handlers for the SQLite-writing
//! domains that moved from Tauri (`commands/states.rs`,
//! `commands/workspaces.rs`, `commands/focus_groups.rs`,
//! `commands/workspace_sections.rs`, `commands/workspace_layouts.rs`,
//! `commands/timer.rs`, `commands/agents.rs` presets DELETE,
//! `commands/projects.rs` minus pick_folder, `window.rs` window_state,
//! and the workspace_layouts startup migration in `src-tauri/src/lib.rs`).
//!
//! Method-gate strategy: every POST route is added to the
//! `post_allowed` allowlist in `main.rs::handle_connection` and
//! dispatched by `dispatch_unit4_post`. GET routes are added to
//! `cli::dispatch` directly.
//!
//! `read_dir`, `enable_worktrees`, and the project add flows can do
//! filesystem walks + git invocations that take noticeable time on
//! large repos. The route is wrapped in `tokio::task::spawn_blocking`
//! in `main.rs` (F5) so the accept loop stays free.

use std::collections::HashMap;

use serde::Deserialize;

use crate::cli_response::CliResponse;

use k2_core::db_ops as dops;
use k2_core::projects_ops as pops;
use k2_core::brand::CLI_NAME;

// ── Helpers ────────────────────────────────────────────────────────────

fn ok_serialized<T: serde::Serialize>(value: T) -> CliResponse {
    match serde_json::to_string(&value) {
        Ok(s) => CliResponse::ok_json(s),
        Err(e) => CliResponse::internal_error(format!("serialize response: {e}")),
    }
}

fn unit_ok(r: Result<(), String>) -> CliResponse {
    match r {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) => CliResponse::bad_request(e),
    }
}

fn serialized<T: serde::Serialize>(r: Result<T, String>) -> CliResponse {
    match r {
        Ok(v) => ok_serialized(v),
        Err(e) => CliResponse::bad_request(e),
    }
}

fn parse_body<T: for<'de> Deserialize<'de>>(body: &[u8]) -> Result<T, CliResponse> {
    serde_json::from_slice(body).map_err(|e| CliResponse::bad_request(format!("invalid JSON: {e}")))
}

fn str_param(params: &HashMap<String, String>, key: &str) -> String {
    params.get(key).cloned().unwrap_or_default()
}

fn opt_str(params: &HashMap<String, String>, key: &str) -> Option<String> {
    params.get(key).cloned().filter(|s| !s.is_empty())
}

fn opt_i64(params: &HashMap<String, String>, key: &str) -> Option<i64> {
    params.get(key).and_then(|v| v.parse::<i64>().ok())
}

// ══════════════════════════════════════════════════════════════════════
// GET handlers (used in cli::dispatch)
// ══════════════════════════════════════════════════════════════════════

// ── Workspaces ────────────────────────────────────────────────────────

pub fn handle_workspaces_list(params: &HashMap<String, String>) -> CliResponse {
    let project_id = str_param(params, "project_id");
    if project_id.is_empty() {
        return CliResponse::bad_request("Missing 'project_id' parameter");
    }
    serialized(dops::workspaces_list(&project_id))
}

// ── Focus groups ──────────────────────────────────────────────────────

pub fn handle_focus_groups_list() -> CliResponse {
    serialized(dops::focus_groups_list())
}

// ── Sections ──────────────────────────────────────────────────────────

pub fn handle_sections_list(params: &HashMap<String, String>) -> CliResponse {
    let project_id = str_param(params, "project_id");
    if project_id.is_empty() {
        return CliResponse::bad_request("Missing 'project_id' parameter");
    }
    serialized(dops::sections_list(&project_id))
}

// ── Workspace layouts ─────────────────────────────────────────────────

pub fn handle_layout_load(params: &HashMap<String, String>) -> CliResponse {
    let project_id = str_param(params, "project_id");
    let workspace_id = str_param(params, "workspace_id");
    if project_id.is_empty() || workspace_id.is_empty() {
        return CliResponse::bad_request("Missing 'project_id'/'workspace_id' parameter");
    }
    // Split-view V14: opt-in `with_revision=1` returns the compare-and-set
    // base alongside the JSON. The default stays the bare serialized
    // `Option<String>` old clients parse.
    let with_revision = matches!(str_param(params, "with_revision").as_str(), "1" | "true");
    if with_revision {
        return match dops::workspace_layout_load_with_revision_read(&project_id, &workspace_id) {
            Ok((layout_json, revision)) => CliResponse::ok_json(
                serde_json::json!({ "layoutJson": layout_json, "revision": revision }).to_string(),
            ),
            Err(e) => CliResponse::bad_request(e),
        };
    }
    // The read pool (speed pass P1): this route writes nothing.
    serialized(dops::workspace_layout_load_with_revision_read(&project_id, &workspace_id).map(|(json, _)| json))
}

pub fn handle_layout_load_all() -> CliResponse {
    serialized(dops::workspace_layout_load_all_read())
}

// ── Tab titles (0.39.39 #676, daemon-canonical) ────────────────────────

/// `GET /cli/workspace/tab-titles?project=<path>` — all daemon-canonical
/// tab titles for a workspace. The renderer hydrates its tab labels from
/// this on workspace load instead of from local layout state. Accepts a
/// project PATH (resolved to project_id); also accepts `project_id`
/// directly for callers that already hold the id.
pub fn handle_tab_titles_list(params: &HashMap<String, String>) -> CliResponse {
    let project_id = match resolve_project_id_param(params) {
        Ok(pid) => pid,
        Err(r) => return r,
    };
    serialized(dops::tab_titles_for_project(&project_id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetTabTitleBody {
    /// Project PATH (the contract field the renderer sends). Resolved to
    /// project_id below. `project_id` is accepted as an alias.
    #[serde(default)]
    project: Option<String>,
    #[serde(default, rename = "projectId")]
    project_id: Option<String>,
    tab_id: String,
    title: String,
    /// Sticky-rename flag (0053). A user's explicit rename sends
    /// `locked: true` so program-generated PTY titles can't overwrite
    /// it. Defaults to false for callers that don't set it.
    #[serde(default)]
    locked: bool,
}

/// `POST /cli/workspace/set-tab-title { project, tabId, title }` (#676).
/// Upserts the daemon-canonical tab title + broadcasts `TabTitleChanged`
/// so a rename in window A shows up in window B + the mobile companion.
/// `project` is the workspace PATH; the handler resolves it to the
/// project_id the storage is keyed by.
pub fn handle_set_tab_title(body: &[u8]) -> CliResponse {
    let b: SetTabTitleBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if b.tab_id.is_empty() {
        return CliResponse::bad_request("Missing 'tabId'");
    }
    // Resolve project_id from either the path (`project`) or an explicit
    // `projectId`. Capture the project PATH too for the event's
    // workspace-scoped filter field.
    let (project_id, project_path) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        if let Some(pid) = b.project_id.as_deref().filter(|s| !s.is_empty()) {
            let path = k2_core::db::schema::Project::get(&conn, pid)
                .ok()
                .map(|p| p.path)
                .unwrap_or_default();
            (pid.to_string(), path)
        } else if let Some(path) = b.project.as_deref().filter(|s| !s.is_empty()) {
            match k2_core::workspace::agent_identity::resolve_project_id(&conn, path) {
                Some(pid) => (pid, path.to_string()),
                None => {
                    return CliResponse::bad_request(format!(
                        "project not registered: {path}"
                    ))
                }
            }
        } else {
            return CliResponse::bad_request("Missing 'project' (or 'projectId')");
        }
    };

    match dops::tab_title_set(&project_id, &b.tab_id, &b.title, b.locked) {
        Ok(()) => {
            let _ = crate::session_events::emit(
                crate::session_events::SessionEvent::TabTitleChanged {
                    workspace_path: project_path,
                    project: project_id.clone(),
                    tab_id: b.tab_id.clone(),
                    title: b.title.clone(),
                    locked: b.locked,
                },
            );
            CliResponse::ok_json(r#"{"success":true}"#.to_string())
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Resolve a project_id from query params accepting either `project_id`
/// or a project `project`/`project_path` PATH.
fn resolve_project_id_param(params: &HashMap<String, String>) -> Result<String, CliResponse> {
    if let Some(pid) = params.get("project_id").filter(|s| !s.is_empty()) {
        return Ok(pid.clone());
    }
    let path = params
        .get("project")
        .or_else(|| params.get("project_path"))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CliResponse::bad_request("Missing 'project' or 'project_id'"))?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    k2_core::workspace::agent_identity::resolve_project_id(&conn, path)
        .ok_or_else(|| CliResponse::bad_request(format!("project not registered: {path}")))
}

// ── Timer ─────────────────────────────────────────────────────────────

pub fn handle_timer_entries_list(params: &HashMap<String, String>) -> CliResponse {
    let start = opt_i64(params, "start");
    let end = opt_i64(params, "end");
    let project_id = opt_str(params, "project_id");
    serialized(dops::timer_entries_list(
        start,
        end,
        project_id.as_deref(),
    ))
}

pub fn handle_timer_entries_export(params: &HashMap<String, String>) -> CliResponse {
    let format = params
        .get("format")
        .cloned()
        .unwrap_or_else(|| "json".to_string());
    let start = opt_i64(params, "start");
    let end = opt_i64(params, "end");
    let project_id = opt_str(params, "project_id");
    match dops::timer_entries_export(&format, start, end, project_id.as_deref()) {
        Ok(s) => CliResponse::ok_text(s),
        Err(e) => CliResponse::bad_request(e),
    }
}

// ── Presets ───────────────────────────────────────────────────────────

pub fn handle_presets_list() -> CliResponse {
    redact_preset_env(serialized(dops::presets_list()))
}

/// K2 vault (§10.4, KV22): preset env keys with sensitive names must hold a
/// `k2v://` reference, not a value.
fn lint_preset_env(env: Option<&str>) -> Result<(), CliResponse> {
    let Some(raw) = env.filter(|e| !e.trim().is_empty()) else { return Ok(()) };
    let Ok(serde_json::Value::Object(m)) = serde_json::from_str::<serde_json::Value>(raw) else { return Ok(()) };
    for (k, v) in m {
        let Some(v) = v.as_str() else { continue };
        if k2_vault::delivery::is_sensitive_name(&k) && !v.trim().is_empty() && !k2_vault::refs::VaultRef::is_ref(v) {
            return Err(CliResponse {
                status: "400 Bad Request",
                content_type: "application/json",
                body: serde_json::json!({ "error": { "code": "use_a_vault_ref", "hint": format!(
                    "{k} looks like a secret; save it with `{CLI_NAME} vault set {k} --scope server < value` and put k2v://server/{k} here"
                ) } })
                .to_string(),
            });
        }
    }
    Ok(())
}

/// KV22: list/get never show a sensitive preset env value (Members can
/// read presets); references show as they are.
fn redact_preset_env(mut r: CliResponse) -> CliResponse {
    fn scrub(p: &mut serde_json::Value) {
        let Some(env) = p.get("env").and_then(|e| e.as_str()).map(str::to_string) else { return };
        let Ok(serde_json::Value::Object(mut m)) = serde_json::from_str::<serde_json::Value>(&env) else { return };
        let mut changed = false;
        for (k, v) in m.iter_mut() {
            if let Some(s) = v.as_str() {
                if k2_vault::delivery::is_sensitive_name(k) && !s.is_empty() && !k2_vault::refs::VaultRef::is_ref(s) {
                    *v = serde_json::Value::String("[hidden]".into());
                    changed = true;
                }
            }
        }
        if changed {
            p["env"] = serde_json::Value::String(serde_json::Value::Object(m).to_string());
        }
    }
    if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&r.body) {
        match &mut v {
            serde_json::Value::Array(a) => a.iter_mut().for_each(scrub),
            o @ serde_json::Value::Object(_) => scrub(o),
            _ => {}
        }
        r.body = v.to_string();
    }
    r
}

// ── Window state ──────────────────────────────────────────────────────

pub fn handle_window_state_get() -> CliResponse {
    serialized(dops::window_state_get())
}

// ── Projects ──────────────────────────────────────────────────────────
// `GET /cli/projects/list` and `/cli/projects/get-icon` are in
// `crate::project_icons` (`?icons=rev`, ETag / 304, 0.46.17).

pub fn handle_projects_get_editors() -> CliResponse {
    ok_serialized(k2_core::editors::get_installed_editors())
}

pub fn handle_projects_get_all_editors() -> CliResponse {
    ok_serialized(k2_core::editors::get_all_editors())
}


// ══════════════════════════════════════════════════════════════════════
// POST handlers (dispatched by `dispatch_unit4_post` in main.rs)
// ══════════════════════════════════════════════════════════════════════

// Workspace States handlers retired with the product feature. Schema
// (`workspace_states` + `projects.tier_id`) intentionally kept for
// migration history; no HTTP surface remains.

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

// ── Workspaces ────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspacesCreateBody {
    project_id: String,
    name: String,
    #[serde(rename = "type")]
    type_: Option<String>,
    branch: Option<String>,
    worktree_path: Option<String>,
}

pub fn handle_workspaces_create(body: &[u8]) -> CliResponse {
    let b: WorkspacesCreateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::workspaces_create(
        &b.project_id,
        &b.name,
        b.type_.as_deref(),
        b.branch.as_deref(),
        b.worktree_path.as_deref(),
    ))
}

pub fn handle_workspaces_delete(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::workspaces_delete(&b.id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceSetNavBody {
    id: String,
    visible: bool,
}

pub fn handle_workspace_set_nav_visible(body: &[u8]) -> CliResponse {
    let b: WorkspaceSetNavBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::workspace_set_nav_visible(&b.id, b.visible))
}

// ── Focus groups ──────────────────────────────────────────────────────

#[derive(Deserialize)]
struct FgCreateBody {
    name: String,
    color: Option<String>,
}

pub fn handle_focus_groups_create(body: &[u8]) -> CliResponse {
    let b: FgCreateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::focus_groups_create(&b.name, b.color.as_deref()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FgUpdateBody {
    id: String,
    name: Option<String>,
    color: Option<String>,
    tab_order: Option<i64>,
}

pub fn handle_focus_groups_update(body: &[u8]) -> CliResponse {
    let b: FgUpdateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::focus_groups_update(
        &b.id,
        b.name.as_deref(),
        b.color.as_deref(),
        b.tab_order,
    ))
}

pub fn handle_focus_groups_delete(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::focus_groups_delete(&b.id))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FgAssignBody {
    project_id: String,
    focus_group_id: Option<String>,
}

pub fn handle_focus_groups_assign(body: &[u8]) -> CliResponse {
    let b: FgAssignBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::focus_groups_assign_project(
        &b.project_id,
        b.focus_group_id.as_deref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FgReconcileBody {
    project_id: String,
}

pub fn handle_focus_groups_reconcile(body: &[u8]) -> CliResponse {
    let b: FgReconcileBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::focus_groups_reconcile_project(&b.project_id))
}

// ── Sections ──────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SectionsCreateBody {
    project_id: String,
    name: String,
    color: Option<String>,
}

pub fn handle_sections_create(body: &[u8]) -> CliResponse {
    let b: SectionsCreateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::sections_create(
        &b.project_id,
        &b.name,
        b.color.as_deref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SectionsUpdateBody {
    id: String,
    name: Option<String>,
    color: Option<String>,
    is_collapsed: Option<i64>,
    tab_order: Option<i64>,
}

pub fn handle_sections_update(body: &[u8]) -> CliResponse {
    let b: SectionsUpdateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::sections_update(
        &b.id,
        b.name.as_deref(),
        b.color.as_deref(),
        b.is_collapsed,
        b.tab_order,
    ))
}

pub fn handle_sections_delete(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::sections_delete(&b.id))
}

#[derive(Deserialize)]
struct ReorderBody {
    ids: Vec<String>,
}

pub fn handle_sections_reorder(body: &[u8]) -> CliResponse {
    let b: ReorderBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::sections_reorder(&b.ids))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SectionsAssignBody {
    workspace_id: String,
    section_id: Option<String>,
}

pub fn handle_sections_assign(body: &[u8]) -> CliResponse {
    let b: SectionsAssignBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(dops::sections_assign_workspace(
        &b.workspace_id,
        b.section_id.as_deref(),
    ))
}

// ── Workspace layouts ─────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LayoutSaveBody {
    project_id: String,
    workspace_id: String,
    layout_json: String,
    /// Split-view V15: the revision this layout was built on. Present →
    /// compare-and-set (409 on mismatch). Absent → last-write-wins (old
    /// clients, D4).
    #[serde(default)]
    base_revision: Option<i64>,
}

pub fn handle_layout_save(body: &[u8]) -> CliResponse {
    let b: LayoutSaveBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    // 0.39.39 (#677.3) — revision-aware save: the daemon stamps a
    // monotonic revision so concurrent tab-order writes from multiple
    // clients resolve last-write-wins deterministically. The new
    // revision rides back in the response (additive — old clients
    // ignore it) and out on the `TabOrderChanged` broadcast so every
    // OTHER client can drop a stale local write whose base is behind.
    match dops::workspace_layout_save_cas(
        &b.project_id,
        &b.workspace_id,
        &b.layout_json,
        b.base_revision,
    ) {
        // Split-view V15: stale base → no write, no broadcast.
        Ok(dops::LayoutSaveOutcome::Conflict(stored)) => CliResponse {
            status: "409 Conflict",
            content_type: "application/json",
            body: serde_json::json!({
                "error": "layout_revision_conflict",
                "revision": stored,
            })
            .to_string(),
        },
        Ok(dops::LayoutSaveOutcome::Saved(revision)) => {
            // Resolve the project PATH for the workspace-scoped event
            // filter. Best-effort: if the project row is gone the event
            // still carries project_id/workspace_id (which the renderer
            // can match on directly) with an empty workspacePath.
            let workspace_path = {
                let db = k2_core::db::shared();
                let conn = db.lock();
                k2_core::db::schema::Project::get(&conn, &b.project_id)
                    .ok()
                    .map(|p| p.path)
                    .unwrap_or_default()
            };
            let _ = crate::session_events::emit(
                crate::session_events::SessionEvent::TabOrderChanged {
                    workspace_path,
                    project: b.project_id.clone(),
                    workspace: b.workspace_id.clone(),
                    revision,
                },
            );
            CliResponse::ok_json(
                serde_json::json!({ "success": true, "revision": revision }).to_string(),
            )
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LayoutDeleteBody {
    project_id: String,
    workspace_id: Option<String>,
}

pub fn handle_layout_delete(body: &[u8]) -> CliResponse {
    let b: LayoutDeleteBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::workspace_layout_delete(
        &b.project_id,
        b.workspace_id.as_deref(),
    ))
}

// ── Timer ─────────────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimerCreateBody {
    id: String,
    project_id: Option<String>,
    start_time: i64,
    end_time: i64,
    duration_seconds: i64,
    memo: Option<String>,
}

pub fn handle_timer_create(body: &[u8]) -> CliResponse {
    let b: TimerCreateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::timer_entry_create(
        &b.id,
        b.project_id.as_deref(),
        b.start_time,
        b.end_time,
        b.duration_seconds,
        b.memo.as_deref(),
    ))
}

pub fn handle_timer_delete(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::timer_entry_delete(&b.id))
}

// ── Presets ───────────────────────────────────────────────────────────

/// `GET /cli/presets/get?id=<preset-id>` — one preset, metadata
/// included. Unknown id → the uniform 404 (indistinguishable from an
/// unknown route, per house 404 discipline).
pub fn handle_presets_get(params: &HashMap<String, String>) -> CliResponse {
    let id = str_param(params, "id");
    if id.is_empty() {
        return CliResponse::bad_request("Missing 'id' parameter");
    }
    match dops::presets_get(&id) {
        Ok(Some(p)) => redact_preset_env(ok_serialized(p)),
        Ok(None) => CliResponse::not_found(),
        Err(e) => CliResponse::bad_request(e),
    }
}

/// W6 (0.40.30): `id` (optional slug — `k2 preset add --id`), plus the
/// migration-0070 metadata columns. `dangerFlags` = JSON array string,
/// `env` = JSON object string, `readiness` = 'bracketed-paste' |
/// 'settle:<ms>' — all validated write-side in `db_ops`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresetsCreateBody {
    label: String,
    command: String,
    icon: Option<String>,
    id: Option<String>,
    danger_flags: Option<String>,
    env: Option<String>,
    readiness: Option<String>,
}

pub fn handle_presets_create(body: &[u8]) -> CliResponse {
    let b: PresetsCreateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = lint_preset_env(b.env.as_deref()) {
        return r;
    }
    serialized(dops::presets_create_full(
        b.id.as_deref(),
        &b.label,
        &b.command,
        b.icon.as_deref(),
        b.danger_flags.as_deref(),
        b.env.as_deref(),
        b.readiness.as_deref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PresetsUpdateBody {
    id: String,
    label: Option<String>,
    command: Option<String>,
    icon: Option<String>,
    enabled: Option<i64>,
    sort_order: Option<i64>,
    /// Metadata fields (W6): omitted = unchanged, `""` = clear to NULL,
    /// anything else = set (validated). Same convention as `icon_url` /
    /// `default_agent` on projects/update.
    danger_flags: Option<String>,
    env: Option<String>,
    readiness: Option<String>,
    /// Migration 0111. POST camelCase `injectFlow` like `dangerFlags`.
    /// Omitted = unchanged, `""` = NULL (Reset), other string = JSON array.
    inject_flow: Option<String>,
}

/// Map the wire convention onto the db_ops one: absent → unchanged,
/// empty string → clear to NULL, value → set.
fn set_or_clear(v: &Option<String>) -> Option<Option<&str>> {
    v.as_ref()
        .map(|s| if s.is_empty() { None } else { Some(s.as_str()) })
}

pub fn handle_presets_update(body: &[u8]) -> CliResponse {
    let b: PresetsUpdateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(r) = lint_preset_env(b.env.as_deref()) {
        return r;
    }
    serialized(dops::presets_update_full(
        &b.id,
        b.label.as_deref(),
        b.command.as_deref(),
        b.icon.as_ref().map(|i| Some(i.as_str())),
        b.enabled,
        b.sort_order,
        set_or_clear(&b.danger_flags),
        set_or_clear(&b.env),
        set_or_clear(&b.readiness),
        set_or_clear(&b.inject_flow),
    ))
}

pub fn handle_presets_delete(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::presets_delete(&b.id))
}

pub fn handle_presets_reorder(body: &[u8]) -> CliResponse {
    let b: ReorderBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(dops::presets_reorder(&b.ids))
}

/// What a preset create or update saves, parsed as its handler parses it. A
/// body the handler refuses saves nothing.
fn preset_write(path: &str, body: &[u8]) -> Option<crate::secret_env_gate::PresetWrite> {
    let (id, command, env) = match path {
        "/cli/presets/create" => parse_body::<PresetsCreateBody>(body).ok().map(|b| (None, Some(b.command), b.env))?,
        "/cli/presets/update" => parse_body::<PresetsUpdateBody>(body).ok().map(|b| (Some(b.id), b.command, b.env))?,
        _ => return None,
    };
    Some(crate::secret_env_gate::PresetWrite { id, command, env })
}

/// A preset write by `opener` (`owner` or `login:<name>`): who may name a
/// vault secret in one ([`crate::secret_env_gate`]), the write, and its line
/// in the Access Audit.
pub fn dispatch_preset_write(path: &str, body: &[u8], opener: Option<&str>) -> CliResponse {
    if let Some(r) = preset_write(path, body).and_then(|w| crate::secret_env_gate::preset_save(opener, &w)) {
        return r;
    }
    let result = dispatch_unit4_post(path, body);
    if result.status.starts_with("200") {
        audit_preset_change(path, body, &result.body, opener);
    }
    result
}

/// One Access Audit line per preset change: who, which preset and which
/// fields, and the names its environment sets. No values.
fn audit_preset_change(path: &str, body: &[u8], answer: &str, opener: Option<&str>) {
    let read = |b: &[u8]| serde_json::from_slice::<serde_json::Value>(b).unwrap_or_default();
    let (sent, saved) = (read(body), read(answer.as_bytes()));
    let what = path.rsplit('/').next().unwrap_or(path);
    let id = [&saved["id"], &sent["id"]].iter().find_map(|v| v.as_str()).unwrap_or("-").to_string();
    let fields: Vec<String> = sent.as_object().map(|o| o.iter().filter(|(k, v)| *k != "id" && !v.is_null()).map(|(k, _)| k.clone()).collect()).unwrap_or_default();
    let env_names: Vec<String> = sent["env"]
        .as_str()
        .and_then(|e| serde_json::from_str::<std::collections::BTreeMap<String, serde_json::Value>>(e).ok())
        .map(|m| m.into_keys().collect())
        .unwrap_or_default();
    let who = opener.unwrap_or("-");
    let mut outcome = format!("ok {what} {id}");
    if !fields.is_empty() {
        outcome.push_str(&format!(": {}", fields.join(", ")));
    }
    if !env_names.is_empty() {
        outcome.push_str(&format!(" (sets {})", env_names.join(", ")));
    }
    let ev = k2_core::auth_audit::AuditEvent::new(PRESET_AUDIT_EVENT, who, outcome, "-", "-", "cli");
    let detail = serde_json::json!({ "change": what, "preset": id, "fields": fields, "envNames": env_names });
    if let Err(e) = k2_core::auth_audit::try_record_detail(&ev, detail) {
        k2_core::log_debug!("[presets] audit: {e}");
    }
}

/// The Access Audit event of a preset change.
pub const PRESET_AUDIT_EVENT: &str = "preset-change";

pub fn handle_presets_reset_built_ins(_body: &[u8]) -> CliResponse {
    serialized(dops::presets_reset_built_ins())
}

// ── Window state ──────────────────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowStateSetBody {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    is_maximized: bool,
    /// When true, only the `is_maximized` flag is touched in the DB —
    /// the position/size fields are left untouched. Used by Tauri's
    /// save-on-close path when the window is currently maximized so
    /// the last windowed geometry is preserved.
    #[serde(default)]
    only_maximized_flag: bool,
}

pub fn handle_window_state_set(body: &[u8]) -> CliResponse {
    let b: WindowStateSetBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let state = dops::WindowState {
        x: b.x,
        y: b.y,
        width: b.width,
        height: b.height,
        is_maximized: b.is_maximized,
    };
    unit_ok(dops::window_state_set(&state, b.only_maximized_flag))
}

// ── Projects: writes ──────────────────────────────────────────────────

#[derive(Deserialize)]
struct ProjectsCreateBody {
    name: String,
    path: String,
    color: Option<String>,
}

/// 0.39.45 (GH #18/#26): broadcast that the projects list changed so
/// every client — other windows, the CLI's next caller, K2 Connect
/// remotes — re-fetches without a manual window reload. APP-LEVEL on
/// the session-events bus.
///
/// Originally framed as "registered project set changed" (membership).
/// Presentation changes (color, order, name, pin, icon, agent mode, …)
/// intentionally use this same event too — clients already treat
/// `ProjectsChanged` as a full-list refetch signal.
fn emit_projects_changed() {
    let _ = crate::session_events::emit(
        crate::session_events::SessionEvent::ProjectsChanged {},
    );
    // Keep the daemon-side FS watcher roots in sync with the project set
    // (Files-drawer multi-writer live refresh).
    crate::fs_live::resync_watches();
    crate::charter_compose_watch::resync_watches();
}

pub fn handle_projects_create(body: &[u8]) -> CliResponse {
    let b: ProjectsCreateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_create(&b.name, &b.path, b.color.as_deref());
    if result.is_ok() {
        emit_projects_changed();
    }
    serialized(result)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectsUpdateBody {
    id: String,
    name: Option<String>,
    color: Option<String>,
    tab_order: Option<i64>,
    worktree_mode: Option<i64>,
    pinned: Option<i64>,
    manually_active: Option<i64>,
    /// Some("data:...") sets it, Some("") clears it, None leaves unchanged.
    icon_url: Option<String>,
    agent_enabled: Option<i64>,
    heartbeat_enabled: Option<i64>,
    agent_mode: Option<String>,
    /// Accepted for wire-compat with old clients; Workspace States retired —
    /// value is ignored (never written).
    #[allow(dead_code)]
    state_id: Option<String>,
    heartbeat_mode: Option<String>,
    heartbeat_schedule: Option<String>,
    /// 0063 — per-workspace default agent (agent_presets preset id, or a
    /// legacy command token like "claude"; stored as given).
    /// Some("...") sets it, Some("") clears to NULL (= inherit the global
    /// default), None leaves unchanged.
    default_agent: Option<String>,
    /// 0106 — per-workspace default model (opaque harness id).
    /// Some("...") sets it, Some("") clears to NULL, None leaves unchanged.
    default_model: Option<String>,
    /// 0106 — splice workspace default on dead resume (0/1). None leaves unchanged.
    force_model_on_resume: Option<i64>,
}

pub fn handle_projects_update(body: &[u8]) -> CliResponse {
    let b: ProjectsUpdateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let icon_param = b.icon_url.as_ref().map(|u| {
        if u.is_empty() {
            None
        } else {
            Some(u.as_str())
        }
    });
    let hb_schedule_param = b.heartbeat_schedule.as_ref().map(|s| {
        if s.is_empty() {
            None
        } else {
            Some(s.as_str())
        }
    });
    let default_agent_param = b.default_agent.as_ref().map(|a| {
        if a.is_empty() {
            None
        } else {
            Some(a.as_str())
        }
    });
    let default_model_param = b.default_model.as_ref().map(|a| {
        if a.trim().is_empty() {
            None
        } else {
            Some(a.as_str())
        }
    });
    // Workspace States retired: never write projects.tier_id.
    let result = pops::projects_update(
        &b.id,
        b.name.as_deref(),
        b.color.as_deref(),
        b.tab_order,
        b.worktree_mode,
        b.pinned,
        b.manually_active,
        icon_param,
        b.agent_enabled,
        b.heartbeat_enabled,
        b.agent_mode,
        None,
        b.heartbeat_mode,
        hb_schedule_param,
        default_agent_param,
        default_model_param,
        b.force_model_on_resume,
    );
    if result.is_ok() {
        let mut fields: Vec<&str> = Vec::new();
        if b.name.is_some() {
            fields.push("name");
        }
        if b.color.is_some() {
            fields.push("color");
        }
        if b.icon_url.is_some() {
            fields.push("image");
        }
        crate::session_events::emit_agent_identity_changed(
            crate::session_events::AgentIdentityTarget::Id(&b.id),
            &fields,
        );
        emit_projects_changed();
    }
    serialized(result)
}

pub fn handle_projects_delete(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    // Projects V1 §4.5 — the PoC removal guard: a workspace that is
    // the Point of Contact of any project group cannot be removed
    // from the server until every affected project has a successor.
    // This is the UI's removal path (RemoveWorkspaceDialog).
    let path: Option<String> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.query_row(
            "SELECT path FROM projects WHERE id = ?1",
            rusqlite::params![b.id],
            |r| r.get::<_, String>(0),
        )
        .ok()
    };
    {
        let display = path
            .as_deref()
            .map(k2_core::workspace::display::agent_display_name)
            .unwrap_or_else(|| b.id.clone());
        if let Some(resp) = crate::project_group_routes::poc_removal_block(&b.id, &display) {
            return resp;
        }
        // Q8: never under the workspace's Apps.
        if let Some(resp) = crate::apps::ownership::removal_block(&b.id, &display) {
            return resp;
        }
    }
    // GH #66: stop the workspace's sessions while the row still exists
    // (the nested-workspace check reads the registry).
    if let Err(e) =
        crate::v2_session_map::stop_workspace_sessions(&b.id, path.as_deref().unwrap_or(""))
    {
        return CliResponse::internal_error(format!("stopping workspace sessions: {e}"));
    }
    let result = pops::projects_delete(&b.id);
    if result.is_ok() {
        emit_projects_changed();
    }
    unit_ok(result)
}

pub fn handle_projects_reorder(body: &[u8]) -> CliResponse {
    let b: ReorderBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_reorder(&b.ids);
    if result.is_ok() {
        emit_projects_changed();
    }
    unit_ok(result)
}

// ── Canonical Active set routes (task #672) ────────────────────────────

/// Current unix time in milliseconds (the renderer's native clock).
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ActiveSnapshot {
    project_ids: Vec<String>,
    active_window_hours: u32,
}

/// `GET /cli/projects/active` → `{ projectIds, activeWindowHours }`.
/// Canonical Active-set snapshot used by the renderer on connect /
/// host-switch. Reads `active_window_hours` from app_settings.
pub fn handle_projects_active() -> CliResponse {
    let window = k2_core::app_settings::load().active_window_hours;
    match pops::compute_active_project_ids_read(now_ms(), window) {
        Ok(ids) => ok_serialized(ActiveSnapshot {
            project_ids: ids,
            active_window_hours: window,
        }),
        Err(e) => CliResponse::internal_error(format!("compute active set: {e}")),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivateBody {
    project_id: String,
}

/// `POST /cli/projects/activate { projectId }` → bump
/// `last_interaction_at` (the workspace was opened/focused), recompute
/// the canonical Active set, broadcast `ActiveChanged`. `{ "ok": true }`.
pub fn handle_projects_activate(body: &[u8]) -> CliResponse {
    let b: ActivateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    // Need clock + un-suppress dismiss immediately (visit-after-dismiss
    // must not wait for the next reaper tick).
    crate::active_reaper::note_workspace_need(&b.project_id);
    CliResponse::ok_json(r#"{"ok":true}"#.to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinBody {
    project_id: String,
    pinned: bool,
}

/// `POST /cli/projects/pin { projectId, pinned }` → set
/// `manually_active` = pinned, recompute, broadcast. `{ "ok": true }`.
pub fn handle_projects_pin(body: &[u8]) -> CliResponse {
    let b: PinBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(e) = pops::projects_set_manually_active(&b.project_id, b.pinned) {
        return CliResponse::bad_request(e);
    }
    crate::active_reaper::recompute_and_broadcast_active();
    CliResponse::ok_json(r#"{"ok":true}"#.to_string())
}

/// `POST /cli/projects/dismiss { projectId }` → clear `manually_active`
/// (if set) AND arm the reaper's grace for this workspace NOW (don't
/// wait for the interaction window to expire), then recompute +
/// broadcast. `{ "ok": true }`.
pub fn handle_projects_dismiss(body: &[u8]) -> CliResponse {
    let b: ActivateBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    if let Err(e) = pops::projects_set_manually_active(&b.project_id, false) {
        return CliResponse::bad_request(e);
    }
    // Dismiss = "remove from Active NOW". Clearing the pin alone is not
    // enough: the Active set is pin OR interacted-within-window, and a
    // workspace being dismissed from the bar always has fresh interaction
    // — so without this clear the recompute below re-adds it immediately
    // and the tile never leaves (the legacy renderer path called
    // touch-interaction-clear for exactly this reason; the canonical
    // handler must too).
    if let Err(e) = pops::projects_touch_interaction_clear(&b.project_id) {
        return CliResponse::bad_request(e);
    }
    // Arm the daemon reaper's grace immediately (PRD §4.2) — the chat is
    // reap-eligible now, gated by the 15s grace + the fire-time
    // re-check; re-activating within the grace cancels it. Heartbeat
    // enablement is not a spare.
    crate::active_reaper::arm_dismiss_grace(&b.project_id);
    crate::active_reaper::recompute_and_broadcast_active();
    CliResponse::ok_json(r#"{"ok":true}"#.to_string())
}

pub fn handle_projects_touch_interaction(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(pops::projects_touch_interaction(&b.id))
}

pub fn handle_projects_touch_interaction_clear(body: &[u8]) -> CliResponse {
    let b: IdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(pops::projects_touch_interaction_clear(&b.id))
}

fn default_true() -> bool {
    true
}

fn default_false() -> bool {
    false
}

#[derive(Deserialize)]
struct PathBody {
    path: String,
    #[serde(default = "default_true", alias = "seedWiki")]
    seed_wiki: bool,
    #[serde(default = "default_true", alias = "seedAgentsMd")]
    seed_agents_md: bool,
    #[serde(default = "default_false", alias = "fanout")]
    fanout: bool,
}

pub fn handle_projects_add_from_path(body: &[u8]) -> CliResponse {
    let b: PathBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_add_from_path_ex(&b.path, b.seed_wiki, b.seed_agents_md, b.fanout);
    if result.is_ok() {
        emit_projects_changed();
    }
    serialized(result)
}

pub fn handle_projects_add_without_git(body: &[u8]) -> CliResponse {
    let b: PathBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_add_without_git_ex(&b.path, b.seed_wiki, b.seed_agents_md, b.fanout);
    if result.is_ok() {
        emit_projects_changed();
    }
    serialized(result)
}

#[derive(Deserialize)]
struct InitGitBody {
    path: String,
    branch: Option<String>,
    #[serde(default = "default_true", alias = "seedWiki")]
    seed_wiki: bool,
    #[serde(default = "default_true", alias = "seedAgentsMd")]
    seed_agents_md: bool,
    #[serde(default = "default_false", alias = "fanout")]
    fanout: bool,
}

pub fn handle_projects_init_git_and_open(body: &[u8]) -> CliResponse {
    let b: InitGitBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_init_git_and_open_ex(
        &b.path,
        b.branch.as_deref(),
        b.seed_wiki,
        b.seed_agents_md,
        b.fanout,
    );
    if result.is_ok() {
        emit_projects_changed();
    }
    // 0.46.4: git didn't run, so the workspace was added and its git steps
    // wait (`k2_core::git_tools`). Say so on the response:
    // `gitWaiting: "git: waiting for Apple's command line tools"`.
    match result {
        Ok(project) if k2_core::git_tools::read_deferred(std::path::Path::new(&b.path)).is_some() => {
            let mut v = serde_json::to_value(&project).unwrap_or_default();
            if let Some(obj) = v.as_object_mut() {
                obj.insert("gitWaiting".into(), serde_json::json!(k2_core::git_tools::waiting_mark()));
            }
            ok_serialized(v)
        }
        other => serialized(other),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectIdBody {
    project_id: String,
}

pub fn handle_projects_enable_worktrees(body: &[u8]) -> CliResponse {
    let b: ProjectIdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    serialized(pops::projects_enable_worktrees(&b.project_id))
}

pub fn handle_projects_detect_icon(body: &[u8]) -> CliResponse {
    let b: ProjectIdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_detect_icon(&b.project_id);
    if result.is_ok() {
        emit_image_changed(&b.project_id);
    }
    serialized(result)
}

/// An agent's picture changed (set / clear / detect): peers refetch.
fn emit_image_changed(project_id: &str) {
    crate::session_events::emit_agent_identity_changed(
        crate::session_events::AgentIdentityTarget::Id(project_id),
        &["image"],
    );
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectsSetIconBody {
    project_id: String,
    data_url: String,
}

pub fn handle_projects_set_icon(body: &[u8]) -> CliResponse {
    let b: ProjectsSetIconBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_set_icon(&b.project_id, &b.data_url);
    if result.is_ok() {
        emit_image_changed(&b.project_id);
    }
    serialized(result)
}

pub fn handle_projects_clear_icon(body: &[u8]) -> CliResponse {
    let b: ProjectIdBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    let result = pops::projects_clear_icon(&b.project_id);
    if result.is_ok() {
        emit_image_changed(&b.project_id);
    }
    unit_ok(result)
}

#[derive(Deserialize)]
struct PathOpBody {
    path: String,
}

pub fn handle_projects_open_in_finder(body: &[u8]) -> CliResponse {
    let b: PathOpBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(k2_core::fs_commands::open_in_finder(&b.path))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenEditorBody {
    editor_id: String,
    path: String,
}

pub fn handle_projects_open_in_editor(body: &[u8]) -> CliResponse {
    let b: OpenEditorBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    // A file that is a live doc: the version the editor opens is noted
    // first (kit v0.21.0), so the editor's save merges from it. A folder,
    // or a file no doc is loaded for, is opened as before.
    crate::docs::opened::before_app_opens(std::path::Path::new(&b.path));
    unit_ok(k2_core::editors::open_in_editor(&b.editor_id, &b.path))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenTerminalBody {
    terminal_app: String,
    path: String,
}

pub fn handle_projects_open_in_terminal(body: &[u8]) -> CliResponse {
    let b: OpenTerminalBody = match parse_body(body) {
        Ok(v) => v,
        Err(r) => return r,
    };
    unit_ok(k2_core::editors::open_in_terminal(
        &b.terminal_app,
        &b.path,
    ))
}

// ══════════════════════════════════════════════════════════════════════
// POST dispatch — single match arm called from main.rs
// ══════════════════════════════════════════════════════════════════════

/// Phase 2 Unit 4 POST dispatch. Unknown paths return 404.
pub fn dispatch_unit4_post(path: &str, body: &[u8]) -> CliResponse {
    match path {
        // Workspaces
        "/cli/workspaces/create" => handle_workspaces_create(body),
        "/cli/workspaces/delete" => handle_workspaces_delete(body),
        "/cli/workspaces/set-nav-visible" => handle_workspace_set_nav_visible(body),

        // Focus groups
        "/cli/focus-groups/create" => handle_focus_groups_create(body),
        "/cli/focus-groups/update" => handle_focus_groups_update(body),
        "/cli/focus-groups/delete" => handle_focus_groups_delete(body),
        "/cli/focus-groups/assign" => handle_focus_groups_assign(body),
        "/cli/focus-groups/reconcile" => handle_focus_groups_reconcile(body),

        // Sections
        "/cli/sections/create" => handle_sections_create(body),
        "/cli/sections/update" => handle_sections_update(body),
        "/cli/sections/delete" => handle_sections_delete(body),
        "/cli/sections/reorder" => handle_sections_reorder(body),
        "/cli/sections/assign" => handle_sections_assign(body),

        // Workspace layouts
        "/cli/workspace-layouts/save" => handle_layout_save(body),
        "/cli/workspace-layouts/delete" => handle_layout_delete(body),

        // Timer
        "/cli/timer/create" => handle_timer_create(body),
        "/cli/timer/delete" => handle_timer_delete(body),

        // Presets
        "/cli/presets/create" => handle_presets_create(body),
        "/cli/presets/update" => handle_presets_update(body),
        "/cli/presets/delete" => handle_presets_delete(body),
        "/cli/presets/reorder" => handle_presets_reorder(body),
        "/cli/presets/reset" => handle_presets_reset_built_ins(body),

        // Window state
        "/cli/window-state/set" => handle_window_state_set(body),

        // Projects
        "/cli/projects/create" => handle_projects_create(body),
        "/cli/projects/update" => handle_projects_update(body),
        "/cli/projects/delete" => handle_projects_delete(body),
        "/cli/projects/reorder" => handle_projects_reorder(body),
        "/cli/projects/touch-interaction" => handle_projects_touch_interaction(body),
        "/cli/projects/touch-interaction-clear" => handle_projects_touch_interaction_clear(body),
        // task #672 — canonical Active mutating routes.
        "/cli/projects/activate" => handle_projects_activate(body),
        "/cli/projects/pin" => handle_projects_pin(body),
        "/cli/projects/dismiss" => handle_projects_dismiss(body),
        "/cli/projects/add-from-path" => handle_projects_add_from_path(body),
        "/cli/projects/add-without-git" => handle_projects_add_without_git(body),
        "/cli/projects/init-git-and-open" => handle_projects_init_git_and_open(body),
        "/cli/projects/enable-worktrees" => handle_projects_enable_worktrees(body),
        "/cli/projects/detect-icon" => handle_projects_detect_icon(body),
        "/cli/projects/set-icon" => handle_projects_set_icon(body),
        "/cli/projects/clear-icon" => handle_projects_clear_icon(body),
        "/cli/projects/open-in-finder" => handle_projects_open_in_finder(body),
        "/cli/projects/open-in-editor" => handle_projects_open_in_editor(body),
        "/cli/projects/open-in-terminal" => handle_projects_open_in_terminal(body),
        "/cli/projects/refresh-editors" => {
            ok_serialized(k2_core::editors::clear_editor_cache())
        }

        _ => CliResponse::not_found(),
    }
}

#[cfg(test)]
mod projects_update_default_agent_tests {
    //! 0063 (agent de-generalization S1) — the `defaultAgent` JSON key on
    //! `POST /cli/projects/update`. Pins the renderer-facing contract:
    //! `"defaultAgent": "<value>"` sets the per-workspace default agent
    //! (stored verbatim — preset id or legacy command token),
    //! `"defaultAgent": ""` clears it back to NULL (= inherit the global
    //! default), and omitting the key leaves it untouched.

    use super::*;

    fn unique(suffix: &str) -> String {
        format!(
            "pda-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            suffix
        )
    }

    fn seed_project(project_id: &str, path: &str) {
        let dbh = k2_core::db::shared();
        let conn = dbh.lock();
        k2_core::db::schema::Project::create(
            &conn, project_id, "Test", path, "#fff", 0, 0, None, None,
        )
        .expect("seed project");
    }

    fn get_default_agent(project_id: &str) -> Option<String> {
        let dbh = k2_core::db::shared();
        let conn = dbh.lock();
        k2_core::db::schema::Project::get(&conn, project_id)
            .expect("project row must exist")
            .default_agent
    }

    #[test]
    fn projects_update_sets_and_clears_default_agent() {
        let project_id = unique("p");
        seed_project(&project_id, &format!("/tmp/{project_id}"));
        assert_eq!(
            get_default_agent(&project_id),
            None,
            "seeded row must start NULL (inherit global)"
        );

        // Set — value stored verbatim, echoed back camelCase in the payload.
        let preset_id = "12345678-abcd-4ef0-9876-fedcba987654";
        let body = serde_json::json!({ "id": project_id, "defaultAgent": preset_id }).to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(
            resp.body.contains(&format!("\"defaultAgent\":\"{preset_id}\"")),
            "response must echo the stored value: {}",
            resp.body
        );
        assert_eq!(get_default_agent(&project_id).as_deref(), Some(preset_id));

        // Omitting the key must leave it untouched.
        let body = serde_json::json!({ "id": project_id, "name": "Renamed" }).to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(
            get_default_agent(&project_id).as_deref(),
            Some(preset_id),
            "update without defaultAgent must not touch the column"
        );

        // Empty string clears back to NULL (same convention as stateId).
        let body = serde_json::json!({ "id": project_id, "defaultAgent": "" }).to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(
            resp.body.contains("\"defaultAgent\":null"),
            "cleared value must echo as null: {}",
            resp.body
        );
        assert_eq!(get_default_agent(&project_id), None);
    }

    fn get_default_model(project_id: &str) -> Option<String> {
        let dbh = k2_core::db::shared();
        let conn = dbh.lock();
        k2_core::db::schema::Project::get(&conn, project_id)
            .expect("project row must exist")
            .default_model
    }

    fn get_force_model_on_resume(project_id: &str) -> i64 {
        let dbh = k2_core::db::shared();
        let conn = dbh.lock();
        k2_core::db::schema::Project::get(&conn, project_id)
            .expect("project row must exist")
            .force_model_on_resume
    }

    #[test]
    fn projects_update_sets_and_clears_default_model() {
        let project_id = unique("dm");
        seed_project(&project_id, &format!("/tmp/{project_id}"));
        assert_eq!(get_default_model(&project_id), None);
        assert_eq!(get_force_model_on_resume(&project_id), 0);

        let body = serde_json::json!({
            "id": project_id,
            "defaultModel": "opus",
            "forceModelOnResume": 1
        })
        .to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(
            resp.body.contains("\"defaultModel\":\"opus\""),
            "response must echo defaultModel: {}",
            resp.body
        );
        assert!(
            resp.body.contains("\"forceModelOnResume\":1"),
            "response must echo forceModelOnResume: {}",
            resp.body
        );
        assert_eq!(get_default_model(&project_id).as_deref(), Some("opus"));
        assert_eq!(get_force_model_on_resume(&project_id), 1);

        let body = serde_json::json!({ "id": project_id, "name": "Renamed" }).to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert_eq!(get_default_model(&project_id).as_deref(), Some("opus"));
        assert_eq!(get_force_model_on_resume(&project_id), 1);

        let body = serde_json::json!({
            "id": project_id,
            "defaultModel": "",
            "forceModelOnResume": 0
        })
        .to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(
            resp.body.contains("\"defaultModel\":null"),
            "cleared defaultModel must echo as null: {}",
            resp.body
        );
        assert_eq!(get_default_model(&project_id), None);
        assert_eq!(get_force_model_on_resume(&project_id), 0);
    }
}

#[cfg(test)]
mod set_tab_title_tests {
    //! 0.39.39 (#676) — `POST /cli/workspace/set-tab-title` persists the
    //! daemon-canonical title AND broadcasts `TabTitleChanged`.

    use super::*;
    use crate::session_events::{self, SessionEvent};
    use parking_lot::Mutex as PLMutex;

    static TEST_LOCK: PLMutex<()> = PLMutex::new(());

    fn unique(suffix: &str) -> String {
        format!(
            "stt-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            suffix
        )
    }

    fn seed_project(project_id: &str, path: &str) {
        let dbh = k2_core::db::shared();
        let conn = dbh.lock();
        k2_core::db::schema::Project::create(
            &conn, project_id, "Test", path, "#fff", 0, 0, None, None,
        )
        .expect("seed project");
    }

    #[test]
    fn set_tab_title_persists_and_emits() {
        let _g = TEST_LOCK.lock();
        let project_id = unique("p");
        let path = format!("/tmp/{project_id}");
        seed_project(&project_id, &path);

        // Subscribe BEFORE the write so we capture the emit.
        let mut rx = session_events::subscribe();

        let body = serde_json::json!({
            "project": path,
            "tabId": "tab-xyz",
            "title": "Hello Tab",
        })
        .to_string();
        let resp = handle_set_tab_title(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(resp.body.contains("\"success\":true"));

        // Persisted under the resolved project_id.
        let titles = dops::tab_titles_for_project(&project_id).expect("list");
        assert_eq!(titles.len(), 1);
        assert_eq!(titles[0].tab_id, "tab-xyz");
        assert_eq!(titles[0].title, "Hello Tab");

        // Broadcast carried the exact contract. The bus is process-
        // global, so drain until we find our probe (by tabId).
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        loop {
            assert!(std::time::Instant::now() < deadline, "no TabTitleChanged seen");
            match rx.try_recv() {
                Ok(SessionEvent::TabTitleChanged {
                    workspace_path,
                    project,
                    tab_id,
                    title,
                    locked,
                }) if tab_id == "tab-xyz" => {
                    assert_eq!(workspace_path, path);
                    assert_eq!(project, project_id);
                    assert_eq!(title, "Hello Tab");
                    assert!(!locked, "body omitted locked → defaults false");
                    break;
                }
                Ok(_) => continue,           // contamination from another test
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => panic!("recv error: {e:?}"),
            }
        }
    }

    #[test]
    fn set_tab_title_rejects_unregistered_project() {
        let _g = TEST_LOCK.lock();
        let body = serde_json::json!({
            "project": "/tmp/definitely-not-registered-xyz",
            "tabId": "t",
            "title": "x",
        })
        .to_string();
        let resp = handle_set_tab_title(body.as_bytes());
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        assert!(resp.body.contains("not registered"));
    }

    #[test]
    fn set_tab_title_rejects_missing_tab_id() {
        let _g = TEST_LOCK.lock();
        let project_id = unique("p");
        let path = format!("/tmp/{project_id}");
        seed_project(&project_id, &path);
        let body = serde_json::json!({ "project": path, "tabId": "", "title": "x" })
            .to_string();
        let resp = handle_set_tab_title(body.as_bytes());
        assert_eq!(resp.status, "400 Bad Request", "body={}", resp.body);
        assert!(resp.body.contains("tabId"));
    }
}

#[cfg(test)]
mod projects_mutate_broadcast_tests {
    //! Remote projects mutate latency Phase 2 — `POST /cli/projects/update`
    //! and `POST /cli/projects/reorder` must emit `ProjectsChanged` so every
    //! client (other windows + K2 Connect remotes) re-fetches the list.
    //! Same subscribe-before-write pattern as `set_tab_title_tests`.

    use super::*;
    use crate::session_events::{self, SessionEvent};
    use parking_lot::Mutex as PLMutex;

    static TEST_LOCK: PLMutex<()> = PLMutex::new(());

    fn unique(suffix: &str) -> String {
        format!(
            "pcb-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            suffix
        )
    }

    fn seed_project(project_id: &str, path: &str, tab_order: i64) {
        let dbh = k2_core::db::shared();
        let conn = dbh.lock();
        k2_core::db::schema::Project::create(
            &conn, project_id, "Test", path, "#fff", tab_order, 0, None, None,
        )
        .expect("seed project");
    }

    /// Drain until a `ProjectsChanged` lands, or fail loudly at the deadline.
    /// The bus is process-global, so skip unrelated events from parallel tests.
    fn expect_projects_changed(rx: &mut tokio::sync::broadcast::Receiver<SessionEvent>) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        loop {
            assert!(
                std::time::Instant::now() < deadline,
                "no ProjectsChanged seen within 500ms"
            );
            match rx.try_recv() {
                Ok(SessionEvent::ProjectsChanged {}) => break,
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(e) => panic!("recv error: {e:?}"),
            }
        }
    }

    #[test]
    fn projects_update_emits_projects_changed() {
        let _g = TEST_LOCK.lock();
        let project_id = unique("p");
        seed_project(&project_id, &format!("/tmp/{project_id}"), 0);

        // Subscribe BEFORE the write so we capture the emit.
        let mut rx = session_events::subscribe();

        let body =
            serde_json::json!({ "id": project_id, "color": "#ff00aa" }).to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(
            resp.body.contains("\"color\":\"#ff00aa\""),
            "response must echo updated color: {}",
            resp.body
        );

        expect_projects_changed(&mut rx);
    }

    fn fields_of(ev: &SessionEvent) -> Vec<String> {
        match ev {
            SessionEvent::AgentIdentityChanged { fields, .. } => fields.clone(),
            other => panic!("not an identity event: {other:?}"),
        }
    }

    /// Agent rename live update: a sidebar name / color / picture change
    /// through `projects/update` names exactly the fields that changed,
    /// with the current values.
    #[test]
    fn projects_update_identity_fields_emit_agent_identity_changed() {
        let _g = TEST_LOCK.lock();
        let project_id = unique("ident");
        seed_project(&project_id, &format!("/tmp/{project_id}"), 0);

        let mut rx = session_events::subscribe();
        let body = serde_json::json!({ "id": project_id, "name": "Ops Desk", "color": "#00ff00" }).to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let evs = session_events::take_identity_events(&mut rx, &project_id);
        assert_eq!(evs.len(), 1, "one identity event: {evs:?}");
        assert_eq!(fields_of(&evs[0]), vec!["name", "color"]);
        let SessionEvent::AgentIdentityChanged { name, color, .. } = &evs[0] else { unreachable!() };
        assert_eq!(name, "Ops Desk");
        assert_eq!(color, "#00ff00");

        // A non-identity field (tab order) is not an identity change.
        let mut rx = session_events::subscribe();
        let body = serde_json::json!({ "id": project_id, "tabOrder": 3 }).to_string();
        let resp = handle_projects_update(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let evs = session_events::take_identity_events(&mut rx, &project_id);
        assert!(evs.is_empty(), "tab order is not identity: {evs:?}");
    }

    /// Set / clear picture: `image` only — the data URL is never on the bus.
    #[test]
    fn projects_icon_routes_emit_image_identity_change() {
        let _g = TEST_LOCK.lock();
        let project_id = unique("icon");
        seed_project(&project_id, &format!("/tmp/{project_id}"), 0);
        let data_url = "data:image/png;base64,iVBORw0KGgo=";

        let mut rx = session_events::subscribe();
        let body = serde_json::json!({ "projectId": project_id, "dataUrl": data_url }).to_string();
        let resp = handle_projects_set_icon(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let evs = session_events::take_identity_events(&mut rx, &project_id);
        assert_eq!(evs.len(), 1, "one identity event: {evs:?}");
        assert_eq!(fields_of(&evs[0]), vec!["image"]);
        let wire = serde_json::to_string(&evs[0]).expect("serialize");
        assert!(!wire.contains("base64"), "image bytes must never ride the bus: {wire}");

        let mut rx = session_events::subscribe();
        let body = serde_json::json!({ "projectId": project_id }).to_string();
        let resp = handle_projects_clear_icon(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        let evs = session_events::take_identity_events(&mut rx, &project_id);
        assert_eq!(evs.len(), 1, "one identity event: {evs:?}");
        assert_eq!(fields_of(&evs[0]), vec!["image"]);
    }

    #[test]
    fn projects_reorder_emits_projects_changed() {
        let _g = TEST_LOCK.lock();
        let id_a = unique("a");
        let id_b = unique("b");
        seed_project(&id_a, &format!("/tmp/{id_a}"), 0);
        seed_project(&id_b, &format!("/tmp/{id_b}"), 1);

        let mut rx = session_events::subscribe();

        let body = serde_json::json!({ "ids": [&id_b, &id_a] }).to_string();
        let resp = handle_projects_reorder(body.as_bytes());
        assert_eq!(resp.status, "200 OK", "body={}", resp.body);
        assert!(
            resp.body.contains("\"success\":true"),
            "reorder must report success: {}",
            resp.body
        );

        expect_projects_changed(&mut rx);
    }
}
