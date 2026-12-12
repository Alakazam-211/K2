//! Desktop mirror route constants and owner-only gate helpers (0.46.4).
//!
//! `k2-daemon::desktop_mirror_routes` supplies the 7 daemon route handlers
//! via [`handle_with`]; the route table, body cap, and refusal shapes live
//! here.

use k2_core::product_name;
use k2_daemon_ctx::CliResponse;

/// Every desktop mirror route (all POST).
pub const ROUTES: &[&str] = &[
    "/cli/agents/build-launch",
    "/cli/agents/editor-context",
    "/cli/agents/teardown-workspace",
    "/cli/heartbeat/preview-schedule",
    "/cli/heartbeat/show-sessions",
    "/cli/skills/list",
    "/cli/workspace/session-get",
];

/// Body cap: the largest body is build-launch's few optional strings.
pub const MAX_BODY: usize = 64 * 1024;

pub fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

fn resp(status: &'static str, body: serde_json::Value) -> CliResponse {
    CliResponse { status, content_type: "application/json", body: body.to_string() }
}

pub fn local_only() -> CliResponse {
    resp(
        "403 Forbidden",
        serde_json::json!({
            "error": "desktop_local_only",
            "message": concat!("This route belongs to this computer's own ", product_name!(), " app. Only this computer's owner token may call it."),
        }),
    )
}

pub fn too_large() -> CliResponse {
    resp(
        "413 Payload Too Large",
        serde_json::json!({ "error": "body_too_large", "max_bytes": MAX_BODY }),
    )
}

/// Gate a desktop mirror route on `owner` before calling `dispatch`.
pub fn handle_with<F>(path: &str, owner: bool, body: &[u8], dispatch: F) -> CliResponse
where
    F: FnOnce(&str, &[u8]) -> CliResponse,
{
    if !owner {
        return local_only();
    }
    dispatch(path, body)
}
