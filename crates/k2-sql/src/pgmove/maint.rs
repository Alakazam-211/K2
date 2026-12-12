//! Shared maintenance-pause lock and sidecar-status refusal helpers for
//! Postgres major moves.
//!
//! Kept in `k2-sql` so `ops`, `routes`, `stale_sweep`, and `supervisor` read
//! the exact same maintenance lock that `k2-daemon`'s `sql::pgmove::k2`
//! adapter toggles during a move.

use std::collections::HashSet;
use std::sync::Mutex;

use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::cli_name;
use k2_daemon_ctx::CliResponse;
use serde_json::json;

#[derive(Default)]
struct Maint {
    /// Workspaces whose guest doors answer 503.
    doors: HashSet<String>,
    /// Databases moving: superuser paths (rotate, grant, revoke, drop, bind,
    /// migrate, the boot seal) refuse them.
    dbs: HashSet<String>,
}

static MAINTENANCE: Mutex<Option<Maint>> = Mutex::new(None);

fn maint() -> std::sync::MutexGuard<'static, Option<Maint>> {
    MAINTENANCE.lock().unwrap_or_else(|p| p.into_inner())
}

/// The guest doors (query, rows) of a workspace whose database is moving
/// answer `503 db_maintenance` (retry after the pause).
pub fn maintenance_response(project_id: &str) -> Option<CliResponse> {
    let on = maint().as_ref().is_some_and(|m| m.doors.contains(project_id));
    on.then(|| CliResponse {
        status: "503 Service Unavailable",
        content_type: "application/json",
        body: json!({
            "error": "db_maintenance",
            "hint": "this workspace's database is moving to a newer Postgres; retry in a minute",
            "retryAfter": 60,
        })
        .to_string(),
    })
}

/// Is this database in a move or rollback right now?
pub fn moving(db: &str) -> bool {
    maint().as_ref().is_some_and(|m| m.dbs.contains(db))
}

/// Toggle the maintenance lock for `(project_id, db)`.
pub fn set_maintenance(project_id: &str, db: &str, on: bool) {
    let mut g = maint();
    let m = g.get_or_insert_with(Maint::default);
    if on {
        m.doors.insert(project_id.to_string());
        m.dbs.insert(db.to_string());
    } else {
        m.doors.remove(project_id);
        m.dbs.remove(db);
    }
}

/// What a move, rollback, forget-old or check meets when the Postgres
/// sidecar isn't running (`sql_server.status`): `(status, code, hint)`,
/// or `None` when it runs.
pub fn sidecar_refusal(
    state: Option<&str>,
    detail: Option<&str>,
    pending: &[String],
) -> Option<(u16, &'static str, String)> {
    let detail = detail.map(str::trim).filter(|d| !d.is_empty());
    let why = detail.map(|d| format!(" ({d})")).unwrap_or_default();
    let then = if pending.is_empty() {
        String::new()
    } else {
        format!(
            "; once it runs, {PRODUCT_NAME} first finishes or undoes the move of {} the last daemon was in",
            pending.join(", ")
        )
    };
    let (code, hint) = match state {
        Some("running") => return None,
        None | Some("not-installed") => (
            "postgres_not_enabled",
            concat!(
                "Postgres isn't enabled on this server: `",
                cli_name!(),
                " db enable` (the owner or an Admin) first"
            )
            .to_string(),
        ),
        Some("stopped") | Some("disabled") => (
            "postgres_stopped",
            format!(
                "Postgres is stopped{why}: start it with `{CLI_NAME} db enable` (the owner or an Admin), then run this again{then}"
            ),
        ),
        Some("installing") => (
            "postgres_starting",
            format!(
                "Postgres is being enabled right now: run this again when `{CLI_NAME} db status` says running{then}"
            ),
        ),
        Some("degraded") => (
            "postgres_unhealthy",
            format!(
                "Postgres is up but doesn't answer{why}: `{CLI_NAME} db doctor` shows why; run this again when `{CLI_NAME} db status --health` says running{then}"
            ),
        ),
        Some(other) => (
            "postgres_unhealthy",
            format!(
                "Postgres is {other}{why}: fix it, then `{CLI_NAME} db enable` (the owner or an Admin) and run this again{then}"
            ),
        ),
    };
    Some((409, code, hint))
}
