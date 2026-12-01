//! Consolidated daemon-owned `/cli/heartbeat/*` route handlers.
//!
//! Pre-0.39.0 the heartbeat HTTP surface was split across two files
//! (`main.rs` carried the CRUD dispatcher + the heartbeat-log endpoint,
//! `heartbeat_launchd_routes.rs` carried the launchd-install handlers)
//! plus a chunk of POST routes that landed inline in `handle_connection`.
//! That split made it hard to see what the daemon actually exposes for
//! heartbeats. 0.39.0 collapses every heartbeat HTTP entry point into
//! this one module so the surface area is auditable in one place.
//!
//! ## Read-side (GET, dispatched via `cli::dispatch`)
//!
//! - `/cli/heartbeat/add` — schedule a new heartbeat (query string;
//!   optional `instructions` = the WAKEUP.md body, written by the daemon).
//! - `/cli/heartbeat/list` / `/cli/heartbeat/list-archived` — list rows.
//! - `/cli/heartbeat/archive` / `/cli/heartbeat/unarchive` — soft delete.
//! - `/cli/heartbeat/remove` — hard delete.
//! - `/cli/heartbeat/enable` / `/cli/heartbeat/set-use-workspace-session`
//!   — flip per-row flags.
//! - `/cli/heartbeat/set-session` — pick the delivery session
//!   (pinned chat / own-auto / a specific saved provider session).
//! - `/cli/heartbeat/edit` / `/cli/heartbeat/rename` — mutate the row.
//! - `/cli/heartbeat/status` — last-N fires for one schedule.
//! - `/cli/heartbeat/fires-list` — recent fires across the project.
//! - `/cli/heartbeat/active-session` — what live session this heartbeat
//!   is currently bound to (used by the chat tab + companion).
//! - `/cli/heartbeat/fire` and `/cli/heartbeat/launch` — manual single
//!   fire (does NOT consult the schedule window).
//! - `/cli/heartbeat-log` — recent fires across every schedule.
//!
//! ## Write-side (POST, dispatched via the routes dispatcher)
//!
//! - `/cli/heartbeat/install-launchd` — install the macOS launchd plist
//!   (or Linux crontab entry) that drives the heartbeat tick.
//! - `/cli/heartbeat/uninstall-launchd` — undo the above.
//! - `/cli/heartbeat/apply-wake-scheduler` — re-apply the user's wake
//!   scheduler settings (off / on_demand / heartbeat).
//!
//! The actual install/uninstall logic lives in
//! `k2_core::heartbeats::install` so headless callers (CLI, daemon
//! boot, future CLI verb) share one implementation. The dispatcher in
//! `routes::dispatcher` provides the POST method gate before this
//! module sees the call.

use std::collections::HashMap;

use serde::Deserialize;

use k2_core::brand::CLI_NAME;
use k2_core::heartbeats as hb;
use k2_core::heartbeats::install as heartbeat_install;

use crate::cli_response::CliResponse;

// ──────────────────────────────────────────────────────────────────────
// POST: launchd installer / wake-scheduler routes
// ──────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct InstallLaunchdBody {
    /// Seconds between heartbeat fires. Defaults to 60 if missing.
    interval_seconds: Option<u32>,
    /// Whether the plist should set `WakeSystem=true`. Defaults to false.
    wake_system: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ApplyWakeSchedulerBody {
    /// One of "off", "on_demand", "heartbeat".
    mode: Option<String>,
    /// Minutes between fires (in "heartbeat" mode). Defaults to 5.
    interval_minutes: Option<u32>,
    /// WakeSystem flag (in "heartbeat" mode). Defaults to false.
    wake_system: Option<bool>,
}

/// Handler for `POST /cli/heartbeat/install-launchd` (older clients).
///
/// Heartbeat S2: there is no OS tick job to install any more — the
/// daemon ticks itself. This removes any leftover job instead and says
/// so. Idempotent.
pub fn handle_install_launchd(body: &[u8]) -> CliResponse {
    let parsed: InstallLaunchdBody = if body.is_empty() {
        InstallLaunchdBody::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
        }
    };
    // The body is still parsed (400 on garbage) but decides nothing.
    let _ = (parsed.interval_seconds, parsed.wake_system);
    match heartbeat_install::retire_os_tick_job() {
        Ok(out) => CliResponse::ok_json(
            serde_json::json!({ "success": true, "message": out.message }).to_string(),
        ),
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Handler for `POST /cli/heartbeat/uninstall-launchd`.
///
/// Unloads + deletes the plist (macOS) or strips the crontab entry
/// (Linux). Idempotent — success on a host that never had the
/// scheduler installed.
pub fn handle_uninstall_launchd(_body: &[u8]) -> CliResponse {
    match heartbeat_install::uninstall_heartbeat_scheduler() {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Handler for `POST /cli/heartbeat/apply-wake-scheduler`.
///
/// Older clients' Settings → Apply. Heartbeat S2: removes any leftover
/// OS tick job (every mode, HB15/W1), re-plans the daemon's wake event
/// from the saved settings, and reports what the daemon does now.
pub fn handle_apply_wake_scheduler(body: &[u8]) -> CliResponse {
    let parsed: ApplyWakeSchedulerBody = if body.is_empty() {
        ApplyWakeSchedulerBody::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
        }
    };
    // HB11: Settings saves `wake_scheduler` to this daemon before it
    // calls Apply, so the one installer reads the saved settings. The
    // body is still parsed (400 on garbage) but no longer decides.
    let _ = (parsed.mode, parsed.interval_minutes, parsed.wake_system);
    match heartbeat_install::apply_wake_scheduler() {
        Ok(msg) => {
            crate::power::replan_wake_now();
            CliResponse::ok_json(
                serde_json::json!({ "success": true, "message": msg }).to_string(),
            )
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Body for `POST /cli/heartbeat/wake`.
#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct SetWakeBody {
    /// "Wake this computer for heartbeats" (D8).
    enabled: bool,
    /// "Also on battery" (D12). Omitted = unchanged.
    on_battery: Option<bool>,
}

/// Handler for `POST /cli/heartbeat/wake` — the one wake switch (D8).
///
/// Turning it on, on a Mac without the helper, shows ONE admin dialog
/// (D11), but only for a local Admin or Owner (power-helper S1; a Member
/// or a remote client gets no dialog). If the user declines, or may not
/// set it up, the switch is saved OFF and `message` says why. Returns
/// `{ success, wakeForHeartbeats, message, wake, awake }` — the same
/// `wake` / `awake` objects as `scheduler-status`.
pub fn handle_set_wake(body: &[u8], caller: crate::power::HelperCaller) -> CliResponse {
    let parsed: SetWakeBody = match serde_json::from_slice(body) {
        Ok(b) => b,
        Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
    };
    match crate::power::set_wake_enabled(parsed.enabled, parsed.on_battery, caller) {
        Ok((on, message)) => {
            let status = crate::power::power().status_json();
            CliResponse::ok_json(
                serde_json::json!({
                    "success": on == parsed.enabled,
                    "wakeForHeartbeats": on,
                    "message": message,
                    "wake": status["wake"],
                    "awake": status["awake"],
                })
                .to_string(),
            )
        }
        Err(e) => CliResponse::bad_request(e),
    }
}

// ──────────────────────────────────────────────────────────────────────
// POST: workspace heartbeat-sessions visibility flag (K2 Connect GAP)
// ──────────────────────────────────────────────────────────────────────
//
// The renderer previously flipped this via the LOCAL
// `k2_workspace_set_show_heartbeat_sessions` Tauri command — which
// misfires when driving a REMOTE host (K2 Connect). This route wraps the
// SAME core fn so the write always lands on the daemon the renderer is
// talking to. Workspace-scoped (a `project_path` in the body), NOT
// owner-only. The dispatcher provides the POST method gate + token gate.

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct SetShowHeartbeatSessionsBody {
    project_path: String,
    enabled: bool,
}

/// Handler for `POST /cli/heartbeat/set-show-sessions`.
///
/// Wraps `k2_core::heartbeats::k2_workspace_set_show_heartbeat_sessions`.
/// Mirrors the `k2_workspace_set_show_heartbeat_sessions` Tauri command.
pub fn handle_set_show_heartbeat_sessions(body: &[u8]) -> CliResponse {
    let parsed: SetShowHeartbeatSessionsBody = if body.is_empty() {
        SetShowHeartbeatSessionsBody::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
        }
    };
    if parsed.project_path.is_empty() {
        return CliResponse::bad_request("missing project_path");
    }
    match hb::k2_workspace_set_show_heartbeat_sessions(parsed.project_path, parsed.enabled) {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) => CliResponse::bad_request(e),
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct ShowHeartbeatSessionsBody {
    project_path: String,
}

/// Handler for `POST /cli/heartbeat/show-sessions` `{project_path}` → `true`
/// / `false`. The READ twin of `set-show-sessions`: wraps
/// `k2_core::heartbeats::k2_workspace_get_show_heartbeat_sessions`, the
/// body of the `k2_workspace_get_show_heartbeat_sessions` Tauri command
/// (which the desktop app now forwards here instead of linking k2-core).
pub fn handle_show_heartbeat_sessions(body: &[u8]) -> CliResponse {
    let parsed: ShowHeartbeatSessionsBody = if body.is_empty() {
        ShowHeartbeatSessionsBody::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
        }
    };
    if parsed.project_path.is_empty() {
        return CliResponse::bad_request("missing project_path");
    }
    crate::cli::respond(hb::k2_workspace_get_show_heartbeat_sessions(parsed.project_path))
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct PreviewScheduleBody {
    mode: String,
    schedule_json: String,
    count: u32,
}

/// Handler for `POST /cli/heartbeat/preview-schedule`
/// `{mode, schedule_json, count}` → the next fire times as
/// `"YYYY-MM-DD HH:MM"` strings (`k2_core::scheduler::preview_fire_times`,
/// formerly the `k2_agents_preview_schedule` Tauri command's body).
/// Pure computation; no project, no DB.
pub fn handle_preview_schedule(body: &[u8]) -> CliResponse {
    let parsed: PreviewScheduleBody = if body.is_empty() {
        PreviewScheduleBody::default()
    } else {
        match serde_json::from_slice(body) {
            Ok(b) => b,
            Err(e) => return CliResponse::bad_request(format!("invalid body: {e}")),
        }
    };
    let times =
        k2_core::scheduler::preview_fire_times(&parsed.mode, &parsed.schedule_json, parsed.count);
    crate::cli::respond::<Vec<String>>(Ok(times))
}

#[cfg(test)]
mod gap_route_tests {
    use super::*;

    #[test]
    fn show_heartbeat_sessions_rejects_missing_project_path_and_garbage() {
        let r = handle_show_heartbeat_sessions(b"{}");
        assert_eq!(r.status, "400 Bad Request");
        assert!(r.body.contains("project_path"), "body={}", r.body);
        let r = handle_show_heartbeat_sessions(b"not json");
        assert_eq!(r.status, "400 Bad Request");
        assert!(r.body.contains("invalid body"), "body={}", r.body);
    }

    #[test]
    fn preview_schedule_returns_a_json_array() {
        let r = handle_preview_schedule(br#"{"mode":"hourly","schedule_json":"{}","count":0}"#);
        assert_eq!(r.status, "200 OK");
        assert_eq!(r.body, "[]");
        let r = handle_preview_schedule(b"not json");
        assert_eq!(r.status, "400 Bad Request");
    }

    #[test]
    fn preview_schedule_is_bounded_for_one_second_steps_and_a_huge_count() {
        // 0.46.4 review: every_seconds=1 with count=u32::MAX grew the list
        // without bound (daemon OOM). Now a quick, capped answer.
        let started = std::time::Instant::now();
        let body = serde_json::json!({
            "mode": "hourly",
            "schedule_json": r#"{"start":"00:00","end":"23:59","every_seconds":1}"#,
            "count": u32::MAX,
        })
        .to_string();
        let r = handle_preview_schedule(body.as_bytes());
        assert_eq!(r.status, "200 OK", "{}", r.body);
        let times: Vec<String> = serde_json::from_str(&r.body).expect("a JSON array");
        assert!(times.len() <= k2_core::scheduler::PREVIEW_MAX_COUNT, "{} times", times.len());
        assert!(started.elapsed() < std::time::Duration::from_secs(30), "took {:?}", started.elapsed());
    }

    #[test]
    fn set_show_heartbeat_sessions_rejects_missing_project_path() {
        let r = handle_set_show_heartbeat_sessions(b"{}");
        assert_eq!(r.status, "400 Bad Request");
        assert!(r.body.contains("project_path"), "body={}", r.body);
    }

    #[test]
    fn set_show_heartbeat_sessions_rejects_garbage_body() {
        let r = handle_set_show_heartbeat_sessions(b"not json");
        assert_eq!(r.status, "400 Bad Request");
        assert!(r.body.contains("invalid body"), "body={}", r.body);
    }
}

#[cfg(test)]
mod fire_disabled_gate_tests {
    //! GH#27 — `/cli/heartbeat/fire` refuses a manual fire on a
    //! DISABLED (enabled=0, non-archived) heartbeat unless `force=1`.
    //! The `Err(..)` return surfaces through `CliResponse::bad_request`
    //! as exactly `{"error":"heartbeat '<name>' is disabled — enable it
    //! or pass --force"}` — the CLI contract a parallel agent codes
    //! against. Archived rows keep the `skipped_archived` shape.

    use super::*;
    use k2_core::db::schema::AgentHeartbeat;

    /// Seed a unique project + one heartbeat row. Returns project_path.
    fn seed(label: &str, enabled: bool, archived: bool) -> String {
        k2_core::db::init_for_tests();
        let path = std::env::temp_dir()
            .join(format!(
                "k2-gh27-fire-{label}-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ))
            .to_string_lossy()
            .into_owned();
        let project_id = uuid::Uuid::new_v4().to_string();
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, 'gh27-fire', ?2)",
            rusqlite::params![project_id, path],
        )
        .unwrap();
        AgentHeartbeat::insert(
            &conn,
            &uuid::Uuid::new_v4().to_string(),
            &project_id,
            "hb",
            "daily",
            "{}",
            ".k2/heartbeats/hb/WAKEUP.md",
            enabled,
        )
        .unwrap();
        if archived {
            AgentHeartbeat::archive(&conn, &project_id, "hb").unwrap();
        }
        path
    }

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Heartbeat S3 T-S3d (HB21, HB24): `heartbeat/list` returns the
    /// stored `nextFireAt` / `waitReason`, and overlays `no_ticks` at
    /// read time when the row is overdue and the daemon ticker (S2,
    /// `last_daemon_tick_at`) has not ticked for over 180 s. The stored
    /// `wait_reason` is not rewritten.
    #[test]
    fn list_returns_next_fire_and_overlays_no_ticks_at_read_time() {
        use k2_core::db::schema::SchedulerMeta;
        let path = seed("s3-no-ticks", true, false);
        let now = chrono::Utc::now();
        let next = (now - chrono::Duration::minutes(5))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let tick = (now - chrono::Duration::minutes(10))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let project_id = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let pid = k2_core::workspace::agent_identity::resolve_project_id(&conn, &path)
                .expect("seeded project resolves");
            AgentHeartbeat::set_wait_state(
                &conn, &pid, "hb", Some(&next), "overdue", Some("not_fired"), &tick,
            )
            .expect("store wait state");
            SchedulerMeta::set(&conn, SchedulerMeta::LAST_DAEMON_TICK_AT, &tick).unwrap();
            pid
        };

        let body = dispatch_get("/cli/heartbeat/list", &path, &params(&[]))
            .expect("list succeeds");
        let rows: serde_json::Value = serde_json::from_str(&body).expect("list is JSON");
        let row = rows
            .as_array()
            .expect("list is an array")
            .iter()
            .find(|r| r["name"] == "hb")
            .expect("seeded row listed");
        assert_eq!(row["nextFireAt"], serde_json::json!(next));
        assert_eq!(row["waitReason"], "no_ticks", "row: {row}");
        assert_eq!(row["waitSince"], serde_json::json!(tick));
        assert!(
            row["waitDetail"].as_str().expect("waitDetail").contains(&tick),
            "detail names the last tick: {row}"
        );

        let db = k2_core::db::shared();
        let conn = db.lock();
        let stored = AgentHeartbeat::get_by_name(&conn, &project_id, "hb")
            .unwrap()
            .expect("row");
        assert_eq!(stored.wait_reason.as_deref(), Some("overdue"), "no_ticks is never stored");

        // A fresh daemon tick: the overlay goes away and the stored reason shows.
        let fresh = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        SchedulerMeta::set(&conn, SchedulerMeta::LAST_DAEMON_TICK_AT, &fresh).unwrap();
        drop(conn);
        let body = dispatch_get("/cli/heartbeat/list", &path, &params(&[])).expect("list");
        let rows: serde_json::Value = serde_json::from_str(&body).expect("JSON");
        let row = rows.as_array().unwrap().iter().find(|r| r["name"] == "hb").unwrap();
        assert_eq!(row["waitReason"], "overdue");
    }

    #[test]
    fn fire_refuses_disabled_heartbeat_without_force() {
        let path = seed("disabled", false, false);
        let err = dispatch_get("/cli/heartbeat/fire", &path, &params(&[("name", "hb")]))
            .expect_err("disabled heartbeat must refuse a manual fire");
        // Exact wire contract — bad_request wraps this verbatim into
        // {"error": "..."}.
        assert_eq!(err, "heartbeat 'hb' is disabled — enable it or pass --force");
    }

    #[test]
    fn fire_force_1_bypasses_the_disabled_gate() {
        let path = seed("forced", false, false);
        let result = dispatch_get(
            "/cli/heartbeat/fire",
            &path,
            &params(&[("name", "hb"), ("force", "1")]),
        );
        // force=1 reaches smart_launch. This scratch workspace has no
        // scheduleable agent, so the launch itself reports that — the
        // point is the disabled refusal is gone.
        let body = result.expect("force=1 must not be refused by the disabled gate");
        assert!(
            !body.contains("is disabled"),
            "force=1 must bypass the disabled refusal, got: {body}"
        );
    }

    #[test]
    fn fire_archived_row_keeps_skipped_archived_shape() {
        // Archived + disabled: the archive check (in smart_launch) owns
        // this case — NOT the disabled refusal.
        let path = seed("archived", false, true);
        let body = dispatch_get("/cli/heartbeat/fire", &path, &params(&[("name", "hb")]))
            .expect("archived rows return the existing skipped_archived JSON, not a 400");
        assert!(
            body.contains("skipped_archived"),
            "archived behavior must be unchanged, got: {body}"
        );
    }

    #[test]
    fn fire_enabled_row_is_unaffected_by_the_gate() {
        let path = seed("enabled", true, false);
        let result =
            dispatch_get("/cli/heartbeat/fire", &path, &params(&[("name", "hb")]));
        let body = result.expect("enabled heartbeat must pass the gate without force");
        assert!(!body.contains("is disabled"), "got: {body}");
    }
}

#[cfg(test)]
mod schedule_tz_route_tests {
    //! 0.46.15 — `heartbeat/add` and `heartbeat/edit` take `tz`: stored on
    //! the row (the `tz` the list shows), cleared by `local` or an empty
    //! value, left alone when absent, and a bad zone is refused naming the
    //! flag with nothing written.

    use super::*;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn seed_project(label: &str) -> String {
        k2_core::db::init_for_tests();
        let path = std::env::temp_dir()
            .join(format!("k2-hb-tz-route-{label}-{}-{}", std::process::id(), uuid::Uuid::new_v4()))
            .to_string_lossy()
            .into_owned();
        std::fs::create_dir_all(&path).expect("mkdir project");
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute(
            "INSERT INTO projects (id, name, path) VALUES (?1, 'hb-tz-route', ?2)",
            rusqlite::params![uuid::Uuid::new_v4().to_string(), path],
        )
        .expect("insert project");
        path
    }

    fn listed_tz(path: &str, name: &str) -> serde_json::Value {
        let body = dispatch_get("/cli/heartbeat/list", path, &params(&[])).expect("list");
        let rows: serde_json::Value = serde_json::from_str(&body).expect("list is JSON");
        rows.as_array()
            .expect("list is an array")
            .iter()
            .find(|r| r["name"] == name)
            .unwrap_or_else(|| panic!("{name} listed: {rows}"))["tz"]
            .clone()
    }

    #[test]
    fn add_and_edit_set_clear_and_refuse_the_zone() {
        let path = seed_project("crud");
        let spec = r#"{"time":"14:15"}"#;
        let added = dispatch_get(
            "/cli/heartbeat/add",
            &path,
            &params(&[("name", "close"), ("frequency", "daily"), ("spec", spec), ("tz", "America/New_York")]),
        )
        .expect("add with tz");
        let added: serde_json::Value = serde_json::from_str(&added).expect("add reply is JSON");
        assert_eq!(added["tz"], "America/New_York", "add reply: {added}");
        assert_eq!(listed_tz(&path, "close"), "America/New_York");

        // A bad zone on add: refused, naming the flag, and no row.
        let err = dispatch_get(
            "/cli/heartbeat/add",
            &path,
            &params(&[("name", "bad"), ("frequency", "daily"), ("spec", spec), ("tz", "Mars/Olympus")]),
        )
        .expect_err("a bad zone is refused");
        assert!(err.contains("--tz 'Mars/Olympus' is not an IANA time zone"), "{err}");
        let body = dispatch_get("/cli/heartbeat/list", &path, &params(&[])).expect("list");
        assert!(!body.contains("\"bad\""), "no row for a refused add: {body}");

        // Edit: --tz alone is a whole edit; the reply names the zone and
        // the next fire it gives.
        let reply =
            dispatch_get("/cli/heartbeat/edit", &path, &params(&[("name", "close"), ("tz", "Europe/London")]))
                .expect("edit tz alone");
        let reply: serde_json::Value = serde_json::from_str(&reply).expect("edit reply is JSON");
        assert_eq!(reply["success"], true, "{reply}");
        assert_eq!(reply["tz"], "Europe/London", "{reply}");
        let next = reply["nextFireAt"].as_str().unwrap_or_else(|| panic!("nextFireAt: {reply}"));
        let next = chrono::DateTime::parse_from_rfc3339(next)
            .expect("rfc3339")
            .with_timezone(&chrono_tz::Europe::London);
        assert_eq!(next.format("%H:%M").to_string(), "14:15", "14:15 London: {reply}");
        assert_eq!(listed_tz(&path, "close"), "Europe/London");

        // A schedule edit without tz keeps the zone.
        dispatch_get(
            "/cli/heartbeat/edit",
            &path,
            &params(&[("name", "close"), ("frequency", "daily"), ("spec", r#"{"time":"16:00"}"#)]),
        )
        .expect("schedule edit");
        assert_eq!(listed_tz(&path, "close"), "Europe/London");

        // A bad zone on edit: refused before the schedule moves.
        let err = dispatch_get(
            "/cli/heartbeat/edit",
            &path,
            &params(&[("name", "close"), ("frequency", "daily"), ("spec", r#"{"time":"08:00"}"#), ("tz", "Nowhere")]),
        )
        .expect_err("bad zone on edit");
        assert!(err.contains("--tz 'Nowhere'"), "{err}");
        let shown = dispatch_get("/cli/heartbeat/show", &path, &params(&[("name", "close")])).expect("show");
        let shown: serde_json::Value = serde_json::from_str(&shown).expect("show is JSON");
        assert_eq!(shown["specJson"], r#"{"time":"16:00"}"#, "schedule unchanged: {shown}");
        assert_eq!(shown["tz"], "Europe/London");

        // `local` and an empty value both clear it.
        dispatch_get("/cli/heartbeat/edit", &path, &params(&[("name", "close"), ("tz", "local")]))
            .expect("tz local");
        assert_eq!(listed_tz(&path, "close"), serde_json::Value::Null);
        dispatch_get("/cli/heartbeat/edit", &path, &params(&[("name", "close"), ("tz", "Asia/Tokyo")]))
            .expect("tz again");
        assert_eq!(listed_tz(&path, "close"), "Asia/Tokyo");
        dispatch_get("/cli/heartbeat/edit", &path, &params(&[("name", "close"), ("tz", "")]))
            .expect("tz empty");
        assert_eq!(listed_tz(&path, "close"), serde_json::Value::Null);
    }

    /// 0.46.15 (Rosson 2026-11-17): an add without `tz` takes the owner's
    /// timezone; `tz=server` picks the server's clock; list, show and the
    /// edit reply carry `zoneLabel` for both kinds.
    #[test]
    fn add_without_tz_takes_the_owner_zone_and_list_labels_each_zone() {
        let _home = k2_core::test_env::TempHome::new();
        k2_core::app_settings::update(serde_json::json!({ "ownerTimezone": "America/Denver" })).expect("owner zone");
        let path = seed_project("owner");
        let server = format!("server clock ({})", k2_core::heartbeats::when::server_zone_name());
        let spec = r#"{"time":"13:00"}"#;

        let added = dispatch_get(
            "/cli/heartbeat/add",
            &path,
            &params(&[("name", "standup"), ("frequency", "daily"), ("spec", spec)]),
        )
        .expect("add without tz");
        let added: serde_json::Value = serde_json::from_str(&added).expect("add reply is JSON");
        assert_eq!(added["tz"], "America/Denver", "{added}");
        assert_eq!(added["tzFrom"], "owner", "{added}");
        assert_eq!(added["zoneLabel"], "America/Denver", "{added}");

        let added = dispatch_get(
            "/cli/heartbeat/add",
            &path,
            &params(&[("name", "box"), ("frequency", "daily"), ("spec", spec), ("tz", "server")]),
        )
        .expect("add tz=server");
        let added: serde_json::Value = serde_json::from_str(&added).expect("add reply is JSON");
        assert_eq!(added["tz"], serde_json::Value::Null, "{added}");
        assert_eq!(added["tzFrom"], "server", "{added}");
        assert_eq!(added["zoneLabel"], server.as_str(), "{added}");

        let body = dispatch_get("/cli/heartbeat/list", &path, &params(&[])).expect("list");
        let rows: serde_json::Value = serde_json::from_str(&body).expect("list is JSON");
        let rows = rows.as_array().expect("list is an array");
        assert_eq!(rows.len(), 2, "{body}");
        for r in rows {
            // The schedule's own time, as stored, beside its zone.
            assert_eq!(r["specJson"], spec, "{r}");
            match r["name"].as_str().expect("name") {
                "standup" => {
                    assert_eq!(r["tz"], "America/Denver", "{r}");
                    assert_eq!(r["zoneLabel"], "America/Denver", "{r}");
                }
                "box" => {
                    assert_eq!(r["tz"], serde_json::Value::Null, "{r}");
                    assert_eq!(r["zoneLabel"], server.as_str(), "{r}");
                }
                other => panic!("unexpected row {other}: {body}"),
            }
        }

        let shown = dispatch_get("/cli/heartbeat/show", &path, &params(&[("name", "box")])).expect("show");
        let shown: serde_json::Value = serde_json::from_str(&shown).expect("show is JSON");
        assert_eq!(shown["zoneLabel"], server.as_str(), "{shown}");

        let reply = dispatch_get("/cli/heartbeat/edit", &path, &params(&[("name", "standup"), ("tz", "server")]))
            .expect("edit tz=server");
        let reply: serde_json::Value = serde_json::from_str(&reply).expect("edit reply is JSON");
        assert_eq!(reply["tz"], serde_json::Value::Null, "{reply}");
        assert_eq!(reply["zoneLabel"], server.as_str(), "{reply}");
        // A schedule edit without tz doesn't bring the owner's zone back.
        dispatch_get(
            "/cli/heartbeat/edit",
            &path,
            &params(&[("name", "standup"), ("frequency", "daily"), ("spec", r#"{"time":"14:00"}"#)]),
        )
        .expect("schedule edit");
        assert_eq!(listed_tz(&path, "standup"), serde_json::Value::Null);
    }
}

// ──────────────────────────────────────────────────────────────────────
// GET: heartbeat CRUD / fires / active-session
// ──────────────────────────────────────────────────────────────────────

thread_local! {
    /// AH18/AH28 — who the current request is (`owner-token`,
    /// `user:<name>`, `app:<name>`, …), set by the dispatcher around the
    /// heartbeat dispatch. Read by [`request_actor`].
    static REQUEST_ACTOR: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Run `f` with `actor` as the request's audit actor (AH18). Always
/// puts the slot back afterward (`None` at the top of a request; a nested
/// call, such as a cross-workspace heartbeat pause naming its actor,
/// restores the dispatcher's).
pub fn with_request_actor<R>(actor: Option<String>, f: impl FnOnce() -> R) -> R {
    struct RestoreOnDrop(Option<String>);
    impl Drop for RestoreOnDrop {
        fn drop(&mut self) {
            let prev = self.0.take();
            REQUEST_ACTOR.with(|c| *c.borrow_mut() = prev);
        }
    }
    let _guard = RestoreOnDrop(REQUEST_ACTOR.with(|c| c.replace(actor)));
    f()
}

/// The audit actor for this request: the slot set by
/// [`with_request_actor`], else the request principal (an agent passport
/// on the TCP prefix arm or the per-cell UDS) as `agent:<handle>`, else
/// `None`.
pub fn request_actor() -> Option<String> {
    if let Some(a) = REQUEST_ACTOR.with(|c| c.borrow().clone()) {
        return Some(a);
    }
    crate::caller_workspace::request_principal()
        .map(|p| crate::routes::http::agent_actor_label(&p))
}

/// Heartbeat-drawer live-update fix + AH18 — wrap a CRUD arm's result:
/// on success, write one `changed` audit row naming the verb and the
/// request actor, then broadcast `heartbeat_roster_changed` so every
/// subscribed client (sidebar drawer, Settings, app sockets) re-fetches.
/// Errors pass through untouched (nothing changed, nothing to announce).
/// Fire/launch and the read routes must NOT come through here.
pub fn with_change(
    project_path: &str,
    name: &str,
    reason: &str,
    result: Result<String, String>,
) -> Result<String, String> {
    if result.is_ok() {
        hb::record_change(project_path, name, reason, request_actor().as_deref());
        broadcast_roster(project_path);
    }
    result
}

/// Emit `heartbeat_roster_changed` for `project_path`.
pub fn broadcast_roster(project_path: &str) {
    // Resolve the project_id the same way the active-session emit does.
    // A miss shouldn't happen right after a successful mutation; if it
    // does, emit with an empty projectId anyway — the WS path filter still
    // routes the nudge on workspacePath.
    let project_id = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
            .unwrap_or_default()
    };
    crate::session_events::emit_heartbeat_roster_changed(project_path, &project_id);
}

/// AH12/AH32 — the edit verb: schedule, instructions, or both. Returns the
/// `changed` reason. Instructions are checked before the schedule moves,
/// so a blank body never leaves a half-applied edit.
pub fn apply_edit(
    project_path: &str,
    name: &str,
    frequency: Option<String>,
    spec_json: Option<String>,
    instructions: Option<String>,
) -> Result<&'static str, String> {
    let frequency = frequency.filter(|f| !f.trim().is_empty());
    if frequency.is_none() && instructions.is_none() {
        return Err("Missing 'frequency' or 'instructions' parameter".to_string());
    }
    if let Some(text) = instructions.as_deref() {
        if text.trim().is_empty() {
            return Err("instructions_required: instructions cannot be blank".to_string());
        }
    }
    if let Some(freq) = frequency.as_ref() {
        hb::k2_heartbeat_edit(
            project_path.to_string(),
            name.to_string(),
            freq.clone(),
            spec_json.unwrap_or_default(),
        )?;
    }
    if let Some(text) = instructions.as_ref() {
        hb::k2_heartbeat_set_instructions(
            project_path.to_string(),
            name.to_string(),
            text.clone(),
        )?;
    }
    Ok(match (frequency.is_some(), instructions.is_some()) {
        (true, true) => "schedule and instructions edited",
        (true, false) => "schedule edited",
        _ => "instructions edited",
    })
}

/// 0.46.15 — [`apply_edit`] plus `--tz`: `Some(zone)` sets the zone the
/// schedule's times are read in, `Some("server")` / `Some("local")` /
/// `Some("")` clears it (the server's clock), `None` leaves it as it is. `--tz` alone is a
/// whole edit. A bad zone is refused before anything changes.
pub fn apply_edit_with_tz(
    project_path: &str,
    name: &str,
    frequency: Option<String>,
    spec_json: Option<String>,
    instructions: Option<String>,
    tz: Option<String>,
) -> Result<String, String> {
    let Some(raw) = tz else {
        return apply_edit(project_path, name, frequency, spec_json, instructions).map(str::to_string);
    };
    k2_core::heartbeats::when::schedule_zone(&raw)?;
    let other = frequency.as_deref().is_some_and(|f| !f.trim().is_empty()) || instructions.is_some();
    let first = if other {
        Some(apply_edit(project_path, name, frequency, spec_json, instructions)?)
    } else {
        None
    };
    let zone = match hb::k2_heartbeat_set_tz(project_path.to_string(), name.to_string(), &raw)? {
        Some(z) => format!("time zone set to {z}"),
        None => format!("time zone cleared: {}", k2_core::heartbeats::when::zone_label(None)),
    };
    Ok(match first {
        Some(r) => format!("{r}; {zone}"),
        None => zone,
    })
}

/// Owner `GET /cli/heartbeat/show?name=` (AH9): the full row plus the
/// WAKEUP.md body (`instructions`) and `wakeupPath`.
fn owner_show(project_path: &str, name: &str) -> Result<String, String> {
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        let project_id =
            k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
                .ok_or_else(|| format!("Project not found: {project_path}"))?;
        let found = k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, &project_id, name)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| hb::no_such_heartbeat(name))?;
        let mut rows = vec![found];
        hb::wait::overlay_no_ticks_now(&conn, &mut rows);
        rows.remove(0)
    };
    let (body, rel) = hb::k2_heartbeat_instructions(project_path, name)?;
    let mut v = hb::rows_with_zone_label(std::slice::from_ref(&row))?.remove(0);
    v["instructions"] = serde_json::Value::String(body);
    v["wakeupPath"] = serde_json::Value::String(rel);
    Ok(v.to_string())
}

/// The reminder routes that change something (POST-only).
pub fn is_reminder_write(path: &str) -> bool {
    matches!(
        path,
        "/cli/heartbeat/reminder/add" | "/cli/heartbeat/reminder/snooze" | "/cli/heartbeat/reminder/cancel"
    )
}

/// A refusal the CLI shows as usage (exit 2): the input was wrong.
fn usage_err(msg: String) -> String {
    format!("{USAGE_ERR_PREFIX}{msg}")
}

/// Marks an `Err` from [`dispatch_get`] as a usage error.
pub const USAGE_ERR_PREFIX: &str = "usage: ";

fn when_input(params: &HashMap<String, String>) -> k2_core::heartbeats::when::WhenInput<'_> {
    let get = |k: &str| params.get(k).map(String::as_str).filter(|v| !v.trim().is_empty());
    k2_core::heartbeats::when::WhenInput { in_: get("in"), at: get("at"), on: get("on"), tz: get("tz") }
}

fn dispatch_reminder(
    verb: &str,
    project_path: &str,
    params: &HashMap<String, String>,
) -> Result<String, String> {
    use k2_core::heartbeats::reminders::{self as rem, NewReminder, SessionChoice};
    let now = chrono::Utc::now();
    // The TCP arm stamps a request actor; the cell socket is always an
    // agent, and its passport says which.
    let actor = request_actor()
        .or_else(|| {
            crate::caller_workspace::principal_from_params(params)
                .map(|p| crate::routes::http::agent_actor_label(&p))
        })
        .unwrap_or_default();
    let name = params.get("name").map(String::as_str).unwrap_or_default().trim();
    let need_name = || -> Result<(), String> {
        if name.is_empty() {
            return Err(usage_err("Missing 'name' parameter".to_string()));
        }
        Ok(())
    };
    let result = match verb {
        "add" => {
            let session = match params.get("session").map(String::as_str).unwrap_or("pinned") {
                "" | "pinned" => SessionChoice::Pinned,
                "own" => SessionChoice::Own,
                other => return Err(usage_err(format!("--session '{other}' is not one of pinned or own"))),
            };
            let new = NewReminder {
                text: params.get("text").map(String::as_str).unwrap_or_default(),
                when: when_input(params),
                name: params.get("name").map(String::as_str),
                file: params.get("file").map(String::as_str).filter(|f| !f.trim().is_empty()),
                session,
                created_by: &actor,
            };
            rem::add(project_path, new, now).map(|v| v.to_string()).map_err(usage_err)?
        }
        "list" => {
            let all = params.get("all").is_some_and(|v| v == "1" || v == "true");
            serde_json::to_string(&rem::list(project_path, all)?).map_err(|e| e.to_string())?
        }
        "show" => {
            need_name()?;
            rem::show(project_path, name)?.to_string()
        }
        "snooze" => {
            need_name()?;
            rem::snooze(project_path, name, when_input(params), &actor, now).map(|v| v.to_string()).map_err(|e| {
                if k2_core::heartbeats::is_no_such_heartbeat(&e) { e } else { usage_err(e) }
            })?
        }
        "cancel" => {
            need_name()?;
            rem::cancel(project_path, name, &actor, now).map(|v| v.to_string()).map_err(|e| {
                if k2_core::heartbeats::is_no_such_heartbeat(&e) { e } else { usage_err(e) }
            })?
        }
        other => return Err(format!("Unknown reminder route: {other}")),
    };
    Ok(result)
}

/// The heartbeat verbs that assume a WAKEUP.md and a repeating schedule
/// don't apply to a reminder (or to the mail digest row, which `k2 mail
/// watch` owns). Refuse them by name with where to go instead, rather than
/// half-working on a row that has no file.
pub(crate) fn refuse_special_row(
    path: &str,
    project_path: &str,
    params: &HashMap<String, String>,
) -> Result<(), String> {
    let guarded = matches!(
        path,
        "/cli/heartbeat/edit"
            | "/cli/heartbeat/rename"
            | "/cli/heartbeat/enable"
            | "/cli/heartbeat/archive"
            | "/cli/heartbeat/unarchive"
            | "/cli/heartbeat/remove"
            | "/cli/heartbeat/show"
    );
    if !guarded {
        return Ok(());
    }
    let Some(name) = params.get("name").filter(|n| !n.is_empty()) else {
        return Ok(());
    };
    let row = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
            .and_then(|pid| k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, &pid, name).ok().flatten())
    };
    match row {
        // Plain words: the heartbeat verbs print a route's error text as is.
        Some(r) if r.is_reminder() && path != "/cli/heartbeat/remove" => Err(format!(
            "'{name}' is a reminder, not a heartbeat. Use: {CLI_NAME} heartbeat remind show|snooze|cancel {name}"
        )),
        Some(r) if r.is_mail_digest() && path != "/cli/heartbeat/show" => Err(format!(
            "'{name}' is this agent's mail digest. Change it with: {CLI_NAME} mail watch digest"
        )),
        _ => Ok(()),
    }
}

/// Dispatch an authenticated `/cli/heartbeat/*` request to the matching
/// core function. Returns the JSON response body on success or an error
/// message the caller turns into a 400 (a `no_such_heartbeat` error into
/// a 404).
///
/// Mirrors the dispatch shape in src-tauri's agent_hooks server (pre-H7)
/// so the CLI sees identical responses regardless of which process is
/// listening. Unrecognized sub-paths return an error string the caller
/// translates into a 400.
pub fn dispatch_get(
    path: &str,
    project_path: &str,
    params: &HashMap<String, String>,
) -> Result<String, String> {
    if let Some(rest) = path.strip_prefix("/cli/heartbeat/reminder/") {
        return dispatch_reminder(rest, project_path, params);
    }
    refuse_special_row(path, project_path, params)?;
    match path {
        "/cli/heartbeat/add" => {
            let name = params.get("name").cloned().unwrap_or_default();
            let frequency = params.get("frequency").cloned().unwrap_or_default();
            let spec_json = params
                .get("spec")
                .cloned()
                .unwrap_or_else(|| "{}".to_string());
            if name.is_empty() || frequency.is_empty() {
                return Err("Missing 'name' or 'frequency' parameter".to_string());
            }
            // S5 HB32: the daemon writes the WAKEUP.md body on its own
            // disk before it answers. Absent/blank = the row waits with
            // `waitReason: wakeup_empty` until instructions are written.
            let instructions = params.get("instructions").cloned();
            // 0.46.15: `--tz <IANA zone>` reads the schedule's times in
            // that zone; `server`, `local` or empty follows the server's
            // clock; absent takes the owner's timezone when one is set
            // (Rosson 2026-11-17), else the server's clock.
            with_change(
                project_path,
                &name,
                "added",
                hb::k2_heartbeat_add_with_tz(
                    project_path.to_string(),
                    name.clone(),
                    frequency,
                    spec_json,
                    instructions,
                    params.get("tz").map(String::as_str),
                )
                .map(|v| v.to_string()),
            )
        }
        // 0.46.15: each row carries `zoneLabel` (its zone, or `server
        // clock (UTC)`), beside its own wall-clock times.
        "/cli/heartbeat/list" => hb::k2_heartbeat_list(project_path.to_string())
            .and_then(|rows| hb::rows_with_zone_label(&rows))
            .map(|rows| serde_json::to_string(&rows).unwrap_or_default()),
        "/cli/heartbeat/show" => {
            let name = params.get("name").cloned().unwrap_or_default();
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            owner_show(project_path, &name)
        }
        "/cli/heartbeat/list-archived" => {
            hb::k2_heartbeat_list_archived(project_path.to_string())
                .and_then(|rows| hb::rows_with_zone_label(&rows))
                .map(|rows| serde_json::to_string(&rows).unwrap_or_default())
        }
        "/cli/heartbeat/archive" => {
            let name = params.get("name").cloned().unwrap_or_default();
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            with_change(
                project_path,
                &name,
                "archived",
                hb::k2_heartbeat_archive(project_path.to_string(), name.clone())
                    .map(|_| r#"{"success":true}"#.to_string()),
            )
        }
        "/cli/heartbeat/unarchive" => {
            let name = params.get("name").cloned().unwrap_or_default();
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            with_change(
                project_path,
                &name,
                "restored from archive",
                hb::k2_heartbeat_unarchive(project_path.to_string(), name.clone())
                    .map(|_| r#"{"success":true}"#.to_string()),
            )
        }
        "/cli/heartbeat/fire" | "/cli/heartbeat/launch" => {
            // Manual single-heartbeat launch — does NOT consult schedule
            // window. Routes through the smart-launch decision tree
            // (fresh-fire / inject-into-live / resume-and-fire) so the
            // CLI, the Tauri Launch button, and the cron tick all share
            // one canonical path. `fire` kept as an alias since the
            // existing CLI verb predates `launch`.
            //
            // GH#27: a DISABLED (enabled=0, non-archived) heartbeat
            // refuses a manual fire unless `force=1` is passed — the
            // CLI's `--force` flag. Archived rows are untouched by this
            // gate; they keep the existing `skipped_archived` response
            // from smart_launch. The scheduler tick never reaches this
            // route (it iterates `list_enabled` directly), so this gate
            // only affects manual fires.
            //
            // AH18: every audit row this manual fire writes carries the
            // request actor (heartbeat_launch reads `request_actor`).
            let name = params.get("name").cloned().unwrap_or_default();
            let force = params
                .get("force")
                .map(|v| v == "1" || v == "true")
                .unwrap_or(false);
            if !force && !name.is_empty() {
                let disabled = {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
                        .and_then(|pid| {
                            k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, &pid, &name)
                                .ok()
                                .flatten()
                        })
                        .map(|hb| !hb.enabled && hb.archived_at.is_none())
                        .unwrap_or(false)
                };
                if disabled {
                    return Err(format!(
                        "heartbeat '{name}' is disabled — enable it or pass --force"
                    ));
                }
            }
            Ok(crate::heartbeat_launch::smart_launch(project_path, &name).to_string())
        }
        "/cli/heartbeat/restart" => {
            // 0.46.9: stop this workspace's heartbeat session so the next
            // fire starts a new one. `project_path` is the caller's own
            // workspace for an agent (stamped from its token; a
            // `workspace=` naming another is refused before this arm),
            // so no "manage its sidecars" switch is needed. History
            // gets a `changed` row naming who did it.
            let name = params.get("name").cloned().unwrap_or_default();
            if name.trim().is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            let (v, history) = crate::heartbeat_launch::restart_session(project_path, &name)?;
            let row_name = v["name"].as_str().unwrap_or(name.as_str()).to_string();
            with_change(project_path, &row_name, &history, Ok(v.to_string()))
        }
        "/cli/heartbeat/remove" => {
            let name = params.get("name").cloned().unwrap_or_default();
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            with_change(
                project_path,
                &name,
                "removed",
                hb::k2_heartbeat_remove(project_path.to_string(), name.clone())
                    .map(|_| r#"{"success":true}"#.to_string()),
            )
        }
        "/cli/heartbeat/enable" => {
            let name = params.get("name").cloned().unwrap_or_default();
            let enabled = params
                .get("enabled")
                .map(|v| v == "true" || v == "1")
                .unwrap_or(true);
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            with_change(
                project_path,
                &name,
                if enabled { "enabled" } else { "disabled" },
                hb::k2_heartbeat_set_enabled(project_path.to_string(), name.clone(), enabled)
                    .map(|_| r#"{"success":true}"#.to_string()),
            )
        }
        "/cli/heartbeat/set-use-workspace-session" => {
            // 0.37.8 — flip the per-heartbeat opt-in to deliver
            // WAKEUP.md into the workspace's pinned chat session
            // instead of the heartbeat's own saved session.
            let name = params.get("name").cloned().unwrap_or_default();
            let enabled = params
                .get("enabled")
                .map(|v| v == "true" || v == "1")
                .unwrap_or(false);
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            with_change(
                project_path,
                &name,
                if enabled {
                    "delivery set to the pinned chat"
                } else {
                    "delivery set to its own session"
                },
                hb::k2_heartbeat_set_use_workspace_session(
                    project_path.to_string(),
                    name.clone(),
                    enabled,
                )
                .map(|_| r#"{"success":true}"#.to_string()),
            )
        }
        "/cli/heartbeat/set-session" => {
            // 0073 — user-selectable delivery session. Modes:
            // `pinned` (workspace pinned chat), `auto` (own session,
            // new on next fire), `session` (a specific saved session;
            // requires `session_id` + `provider`, validated in core:
            // known provider, not the pinned chat session, exists on
            // disk). Success echoes the applied state:
            // {"success":true,"mode":...[,"sessionId","provider"]}.
            let name = params.get("name").cloned().unwrap_or_default();
            let mode = params.get("mode").cloned().unwrap_or_default();
            let session_id = params
                .get("session_id")
                .cloned()
                .filter(|s| !s.is_empty());
            let provider = params
                .get("provider")
                .cloned()
                .filter(|s| !s.is_empty());
            if name.is_empty() || mode.is_empty() {
                return Err("Missing 'name' or 'mode' parameter".to_string());
            }
            let reason = format!("delivery set to {mode}");
            with_change(
                project_path,
                &name,
                &reason,
                hb::k2_heartbeat_set_session(
                    project_path.to_string(),
                    name.clone(),
                    mode,
                    session_id,
                    provider,
                )
                .map(|v| v.to_string()),
            )
        }
        "/cli/heartbeat/edit" => {
            // AH32: schedule (frequency + spec), instructions, or both.
            let name = params.get("name").cloned().unwrap_or_default();
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            let reason = apply_edit_with_tz(
                project_path,
                &name,
                params.get("frequency").cloned(),
                params.get("spec").cloned(),
                params.get("instructions").cloned(),
                params.get("tz").cloned(),
            )?;
            // 0.46.15: with `tz`, the reply says the zone stored and the
            // next fire it gives (the CLI shows both, no schedule math).
            let reply = if params.contains_key("tz") {
                let row = {
                    let db = k2_core::db::shared();
                    let conn = db.lock();
                    k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
                        .and_then(|pid| {
                            k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, &pid, &name).ok().flatten()
                        })
                        .ok_or_else(|| hb::no_such_heartbeat(&name))?
                };
                serde_json::json!({
                    "success": true,
                    "tz": row.tz,
                    "tzFrom": if row.tz.is_some() { "flag" } else { "server" },
                    "zoneLabel": hb::when::zone_label(row.tz.as_deref()),
                    "nextFireAt": row.next_fire_at,
                })
                .to_string()
            } else {
                r#"{"success":true}"#.to_string()
            };
            with_change(project_path, &name, &reason, Ok(reply))
        }
        "/cli/heartbeat/rename" => {
            let old_name = params.get("from").cloned().unwrap_or_default();
            let new_name = params.get("to").cloned().unwrap_or_default();
            if old_name.is_empty() || new_name.is_empty() {
                return Err("Missing 'from' or 'to' parameter".to_string());
            }
            let reason = format!("renamed from {old_name}");
            with_change(
                project_path,
                &new_name,
                &reason,
                hb::k2_heartbeat_rename(project_path.to_string(), old_name, new_name.clone())
                    .map(|_| r#"{"success":true}"#.to_string()),
            )
        }
        "/cli/heartbeat/status" => {
            // Last N fires for a specific schedule name.
            let name = params.get("name").cloned().unwrap_or_default();
            let limit = params
                .get("limit")
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(10)
                .clamp(1, 200);
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            let db = k2_core::db::shared();
            let conn = db.lock();
            let project_id = k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
                .ok_or_else(|| format!("Project not found: {project_path}"))?;
            k2_core::db::schema::HeartbeatFire::list_by_schedule_name(
                &conn,
                &project_id,
                &name,
                limit,
            )
            .map(|rows| serde_json::to_string(&rows).unwrap_or_default())
            .map_err(|e| e.to_string())
        }
        "/cli/heartbeat/fires-list" => {
            // Recent fires for the whole project. Powers the Settings
            // History panel. Migrated alongside the rest of the
            // heartbeat CRUD so the daemon serves the same surface
            // src-tauri did.
            let limit = params
                .get("limit")
                .and_then(|s| s.parse::<i64>().ok());
            hb::k2_heartbeat_fires_list(project_path.to_string(), limit)
                .map(|rows| serde_json::to_string(&rows).unwrap_or_default())
        }
        "/cli/heartbeat/active-session" => {
            // 0036 — heartbeat-active-session lookup. Reads the row's
            // `active_terminal_id` and verifies via session_lookup
            // (covers both legacy session_map and v2_session_map).
            // Returns the agent_name as well so the renderer can pass
            // it to TerminalPane's `attachAgentName` override and
            // /cli/sessions/v2/spawn returns the existing session
            // (reused=true) instead of spawning a duplicate. See
            // `.k2/prds/heartbeat-active-session-tracking.md`.
            let name = params.get("name").cloned().unwrap_or_default();
            if name.is_empty() {
                return Err("Missing 'name' parameter".to_string());
            }
            let db = k2_core::db::shared();
            let conn = db.lock();
            let project_id = k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
                .ok_or_else(|| format!("Project not found: {project_path}"))?;
            let hb_row =
                k2_core::db::schema::AgentHeartbeat::get_by_name(&conn, &project_id, &name)
                    .map_err(|e| e.to_string())?
                    .ok_or_else(|| format!("no heartbeat '{name}'"))?;
            let mut active_id = hb_row.active_terminal_id.clone();
            // Walk both legacy + v2 session maps so we accept any
            // running PTY (heartbeat fresh-fires today land in v2;
            // legacy chat tabs may still be in session_map).
            let (mut active_agent_name, mut session_alive, mut is_v2) =
                match active_id.as_deref() {
                    Some(tid) => match k2_core::session::SessionId::parse(tid) {
                        Some(sid) => {
                            let snap = crate::session_lookup::snapshot_all();
                            let found = snap
                                .iter()
                                .find(|(_n, live)| live.session_id() == sid);
                            match found {
                                Some((nm, live)) => {
                                    (Some(nm.clone()), true, live.is_v2())
                                }
                                None => (None, false, false),
                            }
                        }
                        None => (None, false, false),
                    },
                    None => (None, false, false),
                };
            // Lazy cleanup so the next call reflects reality.
            if active_id.is_some() && !session_alive {
                let _ = k2_core::db::schema::AgentHeartbeat::clear_active_terminal_id(
                    &conn, &project_id, &name,
                );
                active_id = None;
            }
            // Fallback: stamp was null or pointed at a corpse. Scan
            // argv for any live PTY running `--resume <last_session_id>`
            // and surface it. Avoids the duplicate-claude-process
            // problem where clicking a heartbeat row spawns yet
            // another `claude --resume` against an already-running
            // session. When found, stamp the row so subsequent calls
            // go straight through the fast path above.
            if !session_alive {
                if let Some(saved) = hb_row
                    .last_session_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                {
                    let snap = crate::session_lookup::snapshot_all();
                    // Prefer `tab-*` agent names (visible UI tabs) over
                    // daemon-internal agent names. Same ranking
                    // `find_live_for_resume` uses.
                    let mut matches: Vec<&(String, crate::session_lookup::LiveSession)> =
                        snap.iter()
                            .filter(|(_n, live)| {
                                let args = live.args();
                                let mut i = 0;
                                while i + 1 < args.len() {
                                    if (args[i] == "--session-id"
                                        || args[i] == "--resume")
                                        && args[i + 1] == saved
                                    {
                                        return true;
                                    }
                                    i += 1;
                                }
                                false
                            })
                            .collect();
                    matches.sort_by_key(|(n, _)| if n.starts_with("tab-") { 0 } else { 1 });
                    if let Some((nm, live)) = matches.first() {
                        let new_tid = live.session_id().to_string();
                        let _ = k2_core::db::schema::AgentHeartbeat::save_active_terminal_id(
                            &conn, &project_id, &name, &new_tid,
                        );
                        // #677.1 — reconcile re-bound this heartbeat to a
                        // live PTY; broadcast the live flip.
                        crate::session_events::emit_heartbeat_live(
                            "", &project_id, &name, true,
                        );
                        active_id = Some(new_tid);
                        active_agent_name = Some(nm.clone());
                        session_alive = true;
                        is_v2 = live.is_v2();
                    }
                }
            }
            Ok(serde_json::json!({
                "name": hb_row.name,
                "claudeSessionId": hb_row.last_session_id,
                "activeTerminalId": if session_alive { active_id.clone() } else { None },
                "activeAgentName": active_agent_name,
                "sessionAlive": session_alive,
                "isV2": is_v2,
            })
            .to_string())
        }
        _ => Err(format!("Unknown heartbeat route: {path}")),
    }
}

/// Dispatch `/cli/heartbeat-log` (the "all recent fires" diagnostic
/// route). Same pattern as `dispatch_get` but factored out because the
/// URL sits at `/cli/heartbeat-log`, not under `/cli/heartbeat/`.
pub fn dispatch_log(
    project_path: &str,
    params: &HashMap<String, String>,
) -> Result<String, String> {
    let limit = params
        .get("limit")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(50)
        .clamp(1, 500);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let project_id = k2_core::workspace::agent_identity::resolve_project_id(&conn, project_path)
        .ok_or_else(|| format!("Project not found: {project_path}"))?;
    k2_core::db::schema::HeartbeatFire::list_by_project(&conn, &project_id, limit)
        .map(|rows| serde_json::to_string(&rows).unwrap_or_default())
        .map_err(|e| e.to_string())
}
